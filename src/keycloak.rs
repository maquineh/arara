//! Autorização de APIs com access tokens assinados pelo Keycloak.
//!
//! ```no_run
//! use arara::{App, axum::Extension, keycloak::{Keycloak, Principal}};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let keys = Keycloak::from_env()?;
//! let api = App::new()
//!     .before(keys.require("produtos:read"))
//!     .get("/eu", |Extension(user): Extension<Principal>| async move { user.sub });
//! # Ok(())
//! # }
//! ```

use std::{
    collections::{HashMap, HashSet},
    env,
    future::Future,
    pin::Pin,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::Request,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use jsonwebtoken::{
    Algorithm, DecodingKey, Validation, decode, decode_header, get_current_timestamp,
};
use serde::Deserialize;
use tokio::sync::{Mutex, RwLock};
use url::{Host, Url};

const KEY_TTL: Duration = Duration::from_secs(300);
const REFRESH_INTERVAL: Duration = Duration::from_secs(5);
const MAX_JWKS: usize = 256 * 1024;

/// Verificador de uma única combinação de emissor, audience e cliente.
#[derive(Clone)]
pub struct Keycloak(Arc<Verifier>);

struct Verifier {
    client_id: String,
    validation: Validation,
    certs: Url,
    http: reqwest::Client,
    cache: RwLock<Keys>,
    refresh: Mutex<Option<Instant>>,
}

#[derive(Default)]
struct Keys {
    by_id: HashMap<String, Arc<DecodingKey>>,
    fetched: Option<Instant>,
}

/// Identidade e papéis do token já validado. O JWT não é retido.
#[derive(Clone)]
pub struct Principal {
    pub sub: String,
    pub issuer: String,
    /// Expiração do access token em segundos desde a época Unix.
    pub expires_at: u64,
    client_roles: HashSet<String>,
    realm_roles: HashSet<String>,
}

impl Principal {
    /// Nomes literais pertencem ao cliente configurado. `realm:nome` exige papel do realm.
    pub fn has_role(&self, role: &str) -> bool {
        match role.strip_prefix("realm:") {
            Some(name) => !name.is_empty() && self.realm_roles.contains(name),
            None => self.has_client_role(role),
        }
    }

    /// Busca literal, inclusive se o próprio nome começar com `realm:`.
    pub fn has_client_role(&self, role: &str) -> bool {
        !role.is_empty() && self.client_roles.contains(role)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("configuração Keycloak ausente ou inválida em {0}")]
    Invalid(&'static str),
    #[error("não foi possível inicializar o cliente HTTP do Keycloak")]
    Http,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Denied {
    #[error("token ausente ou inválido")]
    Unauthorized,
    #[error("acesso negado")]
    Forbidden,
    #[error("chaves do emissor indisponíveis")]
    Unavailable,
}

impl IntoResponse for Denied {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        };
        let mut response = (
            status,
            [(header::CACHE_CONTROL, "no-store")],
            Json(serde_json::json!({"erro": self.to_string()})),
        )
            .into_response();
        if self == Self::Unauthorized {
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                header::HeaderValue::from_static("Bearer"),
            );
        }
        response
    }
}

#[derive(Deserialize, Default)]
struct Access {
    #[serde(default)]
    roles: HashSet<String>,
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    iss: String,
    typ: String,
    exp: u64,
    nbf: Option<u64>,
    #[serde(default)]
    realm_access: Access,
    #[serde(default)]
    resource_access: HashMap<String, Access>,
}

const ISSUER: &str = "ARARA_KEYCLOAK_ISSUER";
const AUDIENCE: &str = "ARARA_KEYCLOAK_AUDIENCE";
const CLIENT: &str = "ARARA_KEYCLOAK_CLIENT_ID";

fn certs_url(issuer: &str) -> Option<Url> {
    let url = Url::parse(issuer).ok()?;
    let local = match url.host()? {
        Host::Domain(name) => name == "localhost",
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
    };
    if !(url.scheme() == "https" || (url.scheme() == "http" && local))
        || url.as_str() != issuer
        || issuer.ends_with('/')
        || url.query().is_some()
        || url.fragment().is_some()
        || url.password().is_some()
        || !url.username().is_empty()
    {
        return None;
    }
    Url::parse(&format!("{issuer}/protocol/openid-connect/certs")).ok()
}

impl Keycloak {
    /// Lê ARARA_KEYCLOAK_ISSUER, ARARA_KEYCLOAK_AUDIENCE e, opcionalmente,
    /// ARARA_KEYCLOAK_CLIENT_ID. Se omitido, o cliente é a própria audience.
    pub fn from_env() -> Result<Self, ConfigError> {
        let issuer = env::var(ISSUER).map_err(|_| ConfigError::Invalid(ISSUER))?;
        let audience = env::var(AUDIENCE).map_err(|_| ConfigError::Invalid(AUDIENCE))?;
        let client = match env::var(CLIENT) {
            Ok(value) => value,
            Err(env::VarError::NotPresent) => audience.clone(),
            Err(_) => return Err(ConfigError::Invalid(CLIENT)),
        };
        Self::new(&issuer, &audience, &client)
    }

    /// O emissor é a URL canônica do realm, sem barra final. O servidor
    /// jamais escolhe o endereço do JWKS a partir de campos do token.
    pub fn new(issuer: &str, audience: &str, client_id: &str) -> Result<Self, ConfigError> {
        let certs = certs_url(issuer).ok_or(ConfigError::Invalid(ISSUER))?;
        for (key, value) in [(AUDIENCE, audience), (CLIENT, client_id)] {
            if value.is_empty() || value != value.trim() {
                return Err(ConfigError::Invalid(key));
            }
        }
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        validation.set_issuer(&[issuer]);
        validation.set_audience(&[audience]);
        validation.validate_nbf = true;
        validation.leeway = 0;
        let client = reqwest::Client::builder();
        // O ambiente de desenvolvimento em loopback não passa por proxy HTTP.
        let client = if certs.scheme() == "http" {
            client.no_proxy()
        } else {
            client
        };
        let http = client
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| ConfigError::Http)?;
        Ok(Self(Arc::new(Verifier {
            client_id: client_id.to_owned(),
            validation,
            certs,
            http,
            cache: RwLock::default(),
            refresh: Mutex::default(),
        })))
    }

    /// Verifica assinatura, destino e validade de um access token Bearer.
    pub async fn authenticate(&self, headers: &HeaderMap) -> Result<Principal, Denied> {
        let token = bearer(headers).ok_or(Denied::Unauthorized)?;
        let header = decode_header(token).map_err(|_| Denied::Unauthorized)?;
        if header.alg != Algorithm::RS256 {
            return Err(Denied::Unauthorized);
        }
        let kid = header
            .kid
            .filter(|k| (1..=256).contains(&k.len()))
            .ok_or(Denied::Unauthorized)?;
        let key = self.0.key(&kid).await?;
        let mut claims = decode::<Claims>(token, &key, &self.0.validation)
            .map_err(|_| Denied::Unauthorized)?
            .claims;
        let now = get_current_timestamp();
        if claims.typ != "Bearer"
            || claims.sub.trim().is_empty()
            || claims.exp <= now
            || claims.nbf.is_some_and(|start| start > now)
        {
            return Err(Denied::Unauthorized);
        }
        Ok(Principal {
            issuer: claims.iss,
            expires_at: claims.exp,
            sub: claims.sub,
            realm_roles: claims.realm_access.roles,
            client_roles: claims
                .resource_access
                .remove(&self.0.client_id)
                .unwrap_or_default()
                .roles,
        })
    }

    /// Exige um papel de cliente ou, com o prefixo `realm:`, um papel do realm.
    pub async fn authorize(&self, headers: &HeaderMap, role: &str) -> Result<Principal, Denied> {
        let user = self.authenticate(headers).await?;
        user.has_role(role).then_some(user).ok_or(Denied::Forbidden)
    }

    /// Exige um papel de cliente literal, sem interpretar prefixos de namespace.
    pub async fn authorize_client(
        &self,
        headers: &HeaderMap,
        role: &str,
    ) -> Result<Principal, Denied> {
        let user = self.authenticate(headers).await?;
        user.has_client_role(role)
            .then_some(user)
            .ok_or(Denied::Forbidden)
    }

    /// Filtro de `App::before`. Insere o `Principal` nas extensões da requisição.
    pub fn require(
        &self,
        role: impl Into<String>,
    ) -> impl Fn(Request) -> GuardFuture + Clone + Send + Sync + 'static {
        let auth = self.clone();
        let role = Arc::<str>::from(role.into());
        move |mut request| {
            let auth = auth.clone();
            let role = role.clone();
            Box::pin(async move {
                let principal = auth
                    .authorize(request.headers(), &role)
                    .await
                    .map_err(IntoResponse::into_response)?;
                request.extensions_mut().insert(principal);
                Ok(request)
            })
        }
    }
}

type GuardFuture = Pin<Box<dyn Future<Output = Result<Request, Response>> + Send>>;

pub(crate) fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (scheme, rest) = values.next()?.to_str().ok()?.split_once(' ')?;
    let token = rest.trim_start_matches(' ');
    (values.next().is_none()
        && scheme.eq_ignore_ascii_case("bearer")
        && (1..=32768).contains(&token.len())
        && !token.contains([',', ' ', '\t']))
    .then_some(token)
}

impl Keys {
    fn fresh(&self) -> bool {
        self.fetched.is_some_and(|t| t.elapsed() < KEY_TTL)
    }

    fn get(&self, kid: &str) -> Option<Arc<DecodingKey>> {
        self.by_id.get(kid).filter(|_| self.fresh()).cloned()
    }
}

impl Verifier {
    async fn key(&self, kid: &str) -> Result<Arc<DecodingKey>, Denied> {
        // Um kid desconhecido não bloqueia a leitura de chaves ainda válidas.
        if let Some(key) = self.cache.read().await.get(kid) {
            return Ok(key);
        }
        let mut attempted = self.refresh.lock().await;
        {
            let cache = self.cache.read().await;
            if let Some(key) = cache.get(kid) {
                return Ok(key);
            }
            if attempted.is_some_and(|t| t.elapsed() < REFRESH_INTERVAL) {
                return Err(if cache.fresh() {
                    Denied::Unauthorized
                } else {
                    Denied::Unavailable
                });
            }
        }
        *attempted = Some(Instant::now());
        let keys = self.fetch_keys().await;
        *attempted = Some(Instant::now());
        let mut cache = self.cache.write().await;
        cache.by_id = keys.ok_or(Denied::Unavailable)?;
        cache.fetched = Some(Instant::now());
        cache.get(kid).ok_or(Denied::Unauthorized)
    }

    async fn fetch_keys(&self) -> Option<HashMap<String, Arc<DecodingKey>>> {
        let mut response = self.http.get(self.certs.clone()).send().await.ok()?;
        if response.status() != StatusCode::OK {
            return None;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > MAX_JWKS - bytes.len() {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        parse_jwks(&bytes)
    }
}

#[derive(Deserialize)]
struct JwkSet {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kty: String,
    kid: Option<String>,
    alg: Option<String>,
    r#use: Option<String>,
    key_ops: Option<Vec<String>>,
    n: Option<String>,
    e: Option<String>,
}

fn parse_jwks(bytes: &[u8]) -> Option<HashMap<String, Arc<DecodingKey>>> {
    let jwks: JwkSet = serde_json::from_slice(bytes).ok()?;
    let mut keys = HashMap::new();
    for k in jwks.keys {
        if k.kty != "RSA"
            || k.alg.is_some_and(|alg| alg != "RS256")
            || k.r#use.is_some_and(|purpose| purpose != "sig")
            || k.key_ops
                .is_some_and(|ops| !ops.iter().any(|op| op == "verify"))
        {
            continue;
        }
        let Some(kid) = k.kid.filter(|kid| (1..=256).contains(&kid.len())) else {
            continue;
        };
        let key = DecodingKey::from_rsa_components(&k.n?, &k.e?).ok()?;
        if keys.insert(kid, Arc::new(key)).is_some() {
            return None;
        }
    }
    (!keys.is_empty()).then_some(keys)
}

#[cfg(test)]
mod tests;
