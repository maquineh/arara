//! OpenID Connect para clientes web confidenciais.
use super::{AuthError, valid_name, valid_url};
use openidconnect::{
    AccessTokenHash, AuthenticationFlow, AuthorizationCode, ClientId, ClientSecret, CsrfToken,
    IssuerUrl, Nonce, OAuth2TokenResponse, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope,
    TokenResponse,
    core::{CoreClient, CoreJwsSigningAlgorithm as Alg, CoreProviderMetadata, CoreResponseType},
    reqwest::{self, redirect::Policy},
};
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex;
use url::Url;

#[derive(Clone, Copy)]
pub enum GovBr {
    Homologacao,
    Producao,
}

/// Configuração local. O emissor é sempre fornecido pelo operador do serviço.
pub struct Provider {
    pub(super) name: String,
    pub(super) issuer: String,
    id: String,
    secret: String,
    scopes: Vec<String>,
    gov: bool,
    connect_timeout: Duration,
    request_timeout: Duration,
}

impl Provider {
    pub fn oidc(name: &str, issuer: &str, id: &str, secret: &str) -> Self {
        Self {
            name: name.into(),
            issuer: issuer.into(),
            id: id.into(),
            secret: secret.into(),
            scopes: vec!["email".into(), "profile".into()],
            gov: false,
            connect_timeout: Duration::from_secs(4),
            request_timeout: Duration::from_secs(8),
        }
    }
    pub fn google(id: &str, secret: &str) -> Self {
        Self::oidc("google", "https://accounts.google.com", id, secret)
    }
    /// Inclui o GitLab Self-Managed. Use o emissor publicado pela instância.
    pub fn gitlab(issuer: &str, id: &str, secret: &str) -> Self {
        Self::oidc("gitlab", issuer, id, secret)
    }
    pub fn govbr(env: GovBr, id: &str, secret: &str) -> Self {
        let iss = match env {
            GovBr::Homologacao => "https://sso.staging.acesso.gov.br/",
            GovBr::Producao => "https://sso.acesso.gov.br/",
        };
        let mut config = Self::oidc("govbr", iss, id, secret).scopes(&[
            "email",
            "profile",
            "govbr_confiabilidades",
            "govbr_confiabilidades_idtoken",
        ]);
        config.gov = true;
        config
    }
    /// Define explicitamente a espera de conexão e a duração total de cada
    /// requisição HTTP ao emissor, sem alterar a configuração de TLS.
    pub fn http_timeouts(
        mut self,
        connect: Duration,
        request: Duration,
    ) -> Result<Self, AuthError> {
        if connect.is_zero() || request < connect || request.as_millis() > u64::MAX as u128 {
            return Err(AuthError::Configuration);
        }
        self.connect_timeout = connect;
        self.request_timeout = request;
        Ok(self)
    }

    /// Lê os valores opcionais do ambiente apenas quando solicitado pelo aplicativo.
    pub fn http_timeouts_from_env(self) -> Result<Self, AuthError> {
        fn duration(key: &str, default: Duration) -> Result<Duration, AuthError> {
            match std::env::var(key) {
                Ok(ms) => ms
                    .parse::<u64>()
                    .map(Duration::from_millis)
                    .map_err(|_| AuthError::Configuration),
                Err(std::env::VarError::NotPresent) => Ok(default),
                Err(_) => Err(AuthError::Configuration),
            }
        }
        let connect = duration("ARARA_OIDC_CONNECT_MS", self.connect_timeout)?;
        let request = duration("ARARA_OIDC_REQUEST_MS", self.request_timeout)?;
        self.http_timeouts(connect, request)
    }

    /// Substitui os escopos extras. O escopo openid é adicionado automaticamente.
    pub fn scopes(mut self, extra: &[&str]) -> Self {
        self.scopes.clear();
        for s in extra {
            if *s != "openid" && !self.scopes.iter().any(|x| x == s) {
                self.scopes.push((*s).into());
            }
        }
        self
    }
}

pub(super) struct Oidc {
    config: Provider,
    redirect: RedirectUrl,
    http: reqwest::Client,
    cache: Mutex<Option<(Instant, Arc<CoreProviderMetadata>)>>,
}

pub(super) struct Proof {
    nonce: Nonce,
    verifier: PkceCodeVerifier,
}

impl Oidc {
    pub fn new(config: Provider, origin: &str) -> Result<Self, AuthError> {
        use AuthError::Configuration;
        let issuer = valid_url(&config.issuer)?;
        if !valid_name(&config.name)
            || config.issuer.len() > 512
            || !config.issuer.is_ascii()
            || config.id.trim().is_empty()
            || config.secret.trim().is_empty()
            || (origin.starts_with("https:") && issuer.scheme() != "https")
            || config.scopes.iter().any(|s| {
                s.is_empty()
                    || !s
                        .bytes()
                        .all(|b| matches!(b, 0x21 | 0x23..=0x5b | 0x5d..=0x7e))
            })
        {
            return Err(Configuration);
        }
        let http = reqwest::Client::builder()
            .redirect(Policy::none())
            .https_only(issuer.scheme() == "https")
            .connect_timeout(config.connect_timeout)
            .timeout(config.request_timeout)
            .build()
            .map_err(|_| Configuration)?;
        let redirect = RedirectUrl::new(format!("{origin}/auth/{}/callback", config.name))
            .map_err(|_| Configuration)?;
        Ok(Self {
            config,
            redirect,
            http,
            cache: Mutex::new(None),
        })
    }

    pub fn issuer(&self) -> &str {
        &self.config.issuer
    }
    pub fn is_gov(&self) -> bool {
        self.config.gov
    }

    // Uma descoberta por provedor a cada 5 min, apenas quando houver uso.
    // Nenhum endpoint de rede é selecionado com dados do callback.
    async fn metadata(&self) -> Result<Arc<CoreProviderMetadata>, AuthError> {
        let mut cache = self.cache.lock().await;
        if let Some((ts, md)) = cache.as_ref()
            && ts.elapsed() < Duration::from_secs(300)
        {
            return Ok(md.clone());
        }
        let issuer = IssuerUrl::new(self.issuer().into()).map_err(|_| AuthError::Configuration)?;
        let md = CoreProviderMetadata::discover_async(issuer, &self.http)
            .await
            .map_err(|_| AuthError::Upstream)?;
        for value in [
            md.authorization_endpoint().url(),
            md.token_endpoint().ok_or(AuthError::Upstream)?.url(),
            md.jwks_uri().url(),
        ] {
            if value.scheme() != "https"
                && (self.issuer().starts_with("https:")
                    || value.origin() != md.issuer().url().origin())
            {
                return Err(AuthError::Upstream);
            }
            if !value.username().is_empty()
                || value.password().is_some()
                || value.fragment().is_some()
            {
                return Err(AuthError::Upstream);
            }
        }
        let md = Arc::new(md);
        *cache = Some((Instant::now(), md.clone()));
        Ok(md)
    }

    pub async fn authorize(&self, state: &str) -> Result<(String, Proof), AuthError> {
        let meta = self.metadata().await?;
        let client = CoreClient::from_provider_metadata(
            (*meta).clone(),
            ClientId::new(self.config.id.clone()),
            None,
        )
        .set_redirect_uri(self.redirect.clone());
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let state = state.to_owned();
        let (url, _, nonce) = client
            .authorize_url(
                AuthenticationFlow::<CoreResponseType>::AuthorizationCode,
                move || CsrfToken::new(state),
                Nonce::new_random,
            )
            .set_pkce_challenge(challenge)
            .add_scopes(self.config.scopes.iter().cloned().map(Scope::new))
            .url();
        Ok((url.into(), Proof { nonce, verifier }))
    }

    pub async fn verify(&self, proof: Proof, code: String) -> Result<String, AuthError> {
        use AuthError::Invalid;
        let meta = self.metadata().await?;
        let client = CoreClient::from_provider_metadata(
            (*meta).clone(),
            ClientId::new(self.config.id.clone()),
            Some(ClientSecret::new(self.config.secret.clone())),
        )
        .set_redirect_uri(self.redirect.clone());
        let response = client
            .exchange_code(AuthorizationCode::new(code))
            .map_err(|_| AuthError::Upstream)?
            .set_pkce_verifier(proof.verifier)
            .request_async(&self.http)
            .await
            .map_err(|_| Invalid)?;
        let token = response.id_token().ok_or(Invalid)?;
        let alg = token.signing_alg().map_err(|_| Invalid)?;
        if !matches!(alg, Alg::RsaSsaPkcs1V15Sha256 | Alg::RsaSsaPkcs1V15Sha512) {
            return Err(Invalid);
        }
        let verifier = client.id_token_verifier();
        let claims = token.claims(&verifier, &proof.nonce).map_err(|_| Invalid)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Invalid)?
            .as_secs() as i64;
        let sub = claims.subject().as_str();
        if claims.audiences().len() != 1
            || claims
                .authorized_party()
                .is_some_and(|azp| azp.as_str() != self.config.id)
            || !(now - 360..=now + 60).contains(&claims.issue_time().timestamp())
            || sub.is_empty()
            || sub.len() > 255
            || !sub.is_ascii()
        {
            return Err(Invalid);
        }
        if let Some(expected) = claims.access_token_hash() {
            let key = token.signing_key(&verifier).map_err(|_| Invalid)?;
            let actual = AccessTokenHash::from_token(response.access_token(), alg, key)
                .map_err(|_| Invalid)?;
            if &actual != expected {
                return Err(Invalid);
            }
        }
        Ok(sub.to_owned())
    }

    pub fn logout(&self, origin: &str) -> Option<String> {
        if !self.is_gov() {
            return None;
        }
        let mut url = Url::parse(&format!("{}logout", self.issuer())).ok()?;
        url.query_pairs_mut()
            .append_pair("post_logout_redirect_uri", &format!("{origin}/"));
        Some(url.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_timeouts_are_per_client_and_validated() {
        let client = || Provider::google("a", "b");
        let valid = client()
            .http_timeouts(Duration::from_secs(15), Duration::from_secs(30))
            .unwrap();
        assert_eq!(valid.connect_timeout.as_secs(), 15);
        assert_eq!(valid.request_timeout.as_secs(), 30);
        assert_eq!(client().connect_timeout.as_secs(), 4);
        assert_eq!(client().request_timeout.as_secs(), 8);
        assert!(
            client()
                .http_timeouts(Duration::ZERO, Duration::from_secs(5))
                .is_err()
        );
        assert!(
            client()
                .http_timeouts(Duration::from_secs(12), Duration::from_secs(10))
                .is_err()
        );
        assert!(
            client()
                .http_timeouts(Duration::from_secs(1), Duration::MAX)
                .is_err()
        );
    }

    #[test]
    fn providers() {
        let google = Provider::google("a", "b");
        assert_eq!(google.issuer, "https://accounts.google.com");
        let gl = Provider::gitlab("https://git.exemplo.test", "a", "b");
        assert_eq!(gl.issuer, "https://git.exemplo.test");
        for (env, host) in [
            (GovBr::Homologacao, "sso.staging.acesso.gov.br"),
            (GovBr::Producao, "sso.acesso.gov.br"),
        ] {
            let gov = Oidc::new(Provider::govbr(env, "a", "b"), "https://app.test").unwrap();
            assert_eq!(gov.issuer(), format!("https://{host}/"));
            assert_eq!(
                gov.redirect.as_str(),
                "https://app.test/auth/govbr/callback"
            );
            let end = gov.logout("https://app.test").unwrap();
            assert_eq!(
                end,
                format!("https://{host}/logout?post_logout_redirect_uri=https%3A%2F%2Fapp.test%2F")
            );
        }
    }
}

#[cfg(test)]
mod live {
    use super::*;
    // Só lê metadados e chaves públicas. Não envia códigos, IDs ou segredos.
    #[tokio::test]
    #[ignore = "consulta os documentos públicos de descoberta e JWKS dos quatro emissores"]
    async fn discovery_live() {
        let configs = [
            Provider::google("example", "unused"),
            Provider::gitlab("https://gitlab.com", "example", "unused"),
            Provider::govbr(GovBr::Homologacao, "example", "unused"),
            Provider::govbr(GovBr::Producao, "example", "unused"),
        ];
        for cfg in configs {
            let client =
                Oidc::new(cfg.http_timeouts_from_env().unwrap(), "https://app.example").unwrap();
            let md = client
                .metadata()
                .await
                .unwrap_or_else(|_| panic!("falha de descoberta para {}", client.issuer()));
            assert!(!md.jwks().keys().is_empty());
            assert_eq!(md.issuer().as_str(), client.issuer());
            let (url, _) = client.authorize("unused").await.unwrap();
            assert!(url.contains("code_challenge_method=S256"));
            println!("{} verificado", client.issuer());
        }
    }
}
