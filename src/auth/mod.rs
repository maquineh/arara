//! Login federado, sessão local e vínculo explícito de identidades.
#[cfg(any(feature = "postgres", feature = "oracle"))]
mod databases;
#[cfg(feature = "openid2")]
mod legacy;
mod oidc;
mod routes;
mod store;
#[cfg(feature = "openid2")]
pub use legacy::OpenId2;
pub use oidc::{GovBr, Provider};
pub use store::{IdentityStore, SqliteStore, StoreError};

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use hmac::{Hmac, Mac};
use rand::{RngCore, rngs::OsRng};
use serde_json::json;
use sha2::Sha256;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use url::Url;

const FLOW_TTL: Duration = Duration::from_secs(300);
const MAX_LINK_AGE: Duration = Duration::from_secs(600);
const MAX_PENDING: usize = 4096;
const MAX_SESSIONS: usize = 16384;

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("configuração de autenticação inválida")]
    Configuration,
    #[error("provedor não configurado")]
    Unknown,
    #[error("o provedor não está disponível")]
    Upstream,
    #[error("retorno de autenticação inválido ou expirado")]
    Invalid,
    #[error("é necessário entrar")]
    Unauthorized,
    #[error("solicitação recusada")]
    Forbidden,
    #[error("entre novamente antes de vincular")]
    Stale,
    #[error("encerre a sessão antes de entrar novamente")]
    Active,
    #[error("limite de sessões ou logins em andamento atingido")]
    Busy,
    #[error(transparent)]
    Store(#[from] StoreError),
}
impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        use StatusCode as S;
        let status = match self {
            Self::Unknown => S::NOT_FOUND,
            Self::Configuration => S::INTERNAL_SERVER_ERROR,
            Self::Invalid => S::BAD_REQUEST,
            Self::Unauthorized => S::UNAUTHORIZED,
            Self::Forbidden | Self::Stale => S::FORBIDDEN,
            Self::Active | Self::Store(StoreError::Conflict) => S::CONFLICT,
            Self::Upstream => S::BAD_GATEWAY,
            Self::Busy | Self::Store(StoreError::Unavailable) => S::SERVICE_UNAVAILABLE,
        };
        (status, Json(json!({"error":self.to_string()}))).into_response()
    }
}

fn random_token() -> String {
    let mut data = [0; 32];
    OsRng.fill_bytes(&mut data);
    B64.encode(data)
}
fn valid_url(raw: &str) -> Result<Url, AuthError> {
    let url = Url::parse(raw).map_err(|_| AuthError::Configuration)?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if !(url.scheme() == "https" || local && url.scheme() == "http")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
        || raw.trim() != raw
        || raw.contains('\\')
    {
        return Err(AuthError::Configuration);
    }
    Ok(url)
}
fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

enum Backend {
    Oidc(Box<oidc::Oidc>),
    #[cfg(feature = "openid2")]
    Legacy(Box<OpenId2>),
}
impl Backend {
    fn issuer(&self) -> &str {
        match self {
            Self::Oidc(p) => p.issuer(),
            #[cfg(feature = "openid2")]
            Self::Legacy(p) => p.issuer(),
        }
    }
}
struct Flow {
    created: Instant,
    name: String,
    proof: Option<oidc::Proof>,
    link: Option<String>,
}

/// Identidade pública inserida como Extension pelo middleware de proteção.
#[derive(Clone, Debug, serde::Serialize)]
pub struct User {
    pub user_id: String,
    pub provider: String,
}
#[derive(Clone)]
struct Session {
    user: User,
    csrf: String,
    authenticated: Instant,
    logout: Option<String>,
    action: Arc<Mutex<()>>,
}
struct Inner {
    origin: String,
    key: [u8; 32],
    ttl: Duration,
    providers: BTreeMap<String, Backend>,
    store: Arc<dyn IdentityStore>,
    flows: Mutex<HashMap<String, Flow>>,
    sessions: Mutex<HashMap<String, Session>>,
}

#[derive(Clone)]
pub struct Auth(Arc<Inner>);
pub struct AuthBuilder {
    origin: String,
    key: [u8; 32],
    ttl: Duration,
    providers: Vec<Provider>,
    #[cfg(feature = "openid2")]
    legacy: Vec<OpenId2>,
    store: Arc<dyn IdentityStore>,
}
impl Auth {
    /// A chave aleatória de 32 bytes deve permanecer estável enquanto houver vínculos.
    pub fn builder(
        origin: &str,
        key: [u8; 32],
        store: impl IdentityStore + 'static,
    ) -> AuthBuilder {
        AuthBuilder {
            origin: origin.into(),
            key,
            ttl: Duration::from_secs(3600),
            providers: vec![],
            #[cfg(feature = "openid2")]
            legacy: vec![],
            store: Arc::new(store),
        }
    }
    fn tag(&self, domain: &str, value: &str) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0.key).expect("32 bytes");
        mac.update(domain.as_bytes());
        mac.update(&[0]);
        mac.update(value.as_bytes());
        B64.encode(mac.finalize().into_bytes())
    }
}

impl AuthBuilder {
    pub fn provider(mut self, provider: Provider) -> Self {
        self.providers.push(provider);
        self
    }
    #[cfg(feature = "openid2")]
    pub fn openid2(mut self, provider: OpenId2) -> Self {
        self.legacy.push(provider);
        self
    }
    /// Tempo absoluto de sessão. O vínculo não prolonga a autenticação inicial.
    pub fn session_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }
    pub fn build(self) -> Result<Auth, AuthError> {
        use AuthError::Configuration;
        let origin = valid_url(&self.origin)?;
        if origin.origin().ascii_serialization() != self.origin
            || self.key == [0; 32]
            || !(1..=86400).contains(&self.ttl.as_secs())
        {
            return Err(Configuration);
        }
        let mut providers = BTreeMap::new();
        let mut insert = |name: String, backend: Backend| {
            if !valid_name(&name)
                || backend.issuer().len() > 512
                || providers.contains_key(&name)
                || providers
                    .values()
                    .any(|b: &Backend| b.issuer() == backend.issuer())
            {
                return Err(Configuration);
            }
            providers.insert(name, backend);
            Ok(())
        };
        for config in self.providers {
            insert(
                config.name.clone(),
                Backend::Oidc(Box::new(oidc::Oidc::new(config, &self.origin)?)),
            )?;
        }
        #[cfg(feature = "openid2")]
        for p in self.legacy {
            insert(p.name().into(), Backend::Legacy(Box::new(p)))?;
        }
        if providers.is_empty() {
            return Err(Configuration);
        }
        Ok(Auth(Arc::new(Inner {
            origin: self.origin,
            key: self.key,
            ttl: self.ttl,
            providers,
            store: self.store,
            flows: Mutex::default(),
            sessions: Mutex::default(),
        })))
    }
}
