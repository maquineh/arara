//! Descoberta por configuração local e leases do Redis. As origens e os
//! nomes dos serviços são configuração de infraestrutura confiável.
//! Nunca exponha registro ou escolha de destino a um cliente HTTP.

mod client;
mod registry;
pub use registry::{Lease, Registration};

use crate::circuit::{CallError, CircuitBreaker, CircuitPolicy};
use crate::resilience::{Failure, Policy};
use registry::Registry;
use reqwest::{Client, StatusCode};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    sync::{Arc, Mutex},
};
use url::{Host, Url};

const BODY_LIMIT: usize = 1024 * 1024;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("configuração de descoberta inválida")]
    Configuration,
    #[error("certificados mTLS inválidos, incompletos ou origem sem HTTPS")]
    Tls,
    #[error("limite de concorrência do serviço atingido")]
    Busy,
    #[error("registro de serviços indisponível")]
    Registry,
    #[error("registro de serviços lotado")]
    Capacity,
    #[error("registro expirado")]
    Expired,
    #[error("nenhuma instância disponível")]
    NotFound,
    #[error("caminho de serviço inválido")]
    Path,
    #[error("circuito aberto ou em recuperação")]
    Open,
    #[error("serviço excedeu o prazo")]
    Timeout,
    #[error("falha na comunicação com o serviço")]
    Transport,
    #[error("serviço respondeu com HTTP {0}")]
    Server(StatusCode),
    #[error("resposta maior que 1 MiB")]
    BodyLimit,
}

type Result<T> = std::result::Result<T, Error>;
type Services = BTreeMap<String, BTreeSet<Url>>;

#[derive(Debug, Serialize)]
pub struct ServiceStatus {
    pub name: String,
    pub instances: usize,
    pub state: String,
    pub failures: u64,
}

pub struct Response {
    pub status: StatusCode,
    pub body: Vec<u8>,
}

#[derive(Clone)]
pub struct Discovery {
    registry: Option<Registry>,
    fixed: Arc<Services>,
    pub(crate) client: Client,
    policies: Arc<BTreeMap<String, Policy>>,
    policy: CircuitPolicy,
    routes: Arc<Mutex<BTreeMap<String, Route>>>,
}

struct Route {
    next: usize,
    circuit: CircuitBreaker,
}

fn setting(name: &str) -> Result<Option<String>> {
    env::var_os(name)
        .map(|s| s.into_string().map_err(|_| Error::Configuration))
        .transpose()
}

fn validate_name(name: &str) -> Result<()> {
    if !(1..=63).contains(&name.len())
        || !name.starts_with(|ch: char| ch.is_ascii_alphanumeric())
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return Err(Error::Configuration);
    }
    Ok(())
}

fn origin(raw: &str) -> Result<Url> {
    let (_, authority) = raw.split_once("://").ok_or(Error::Configuration)?;
    if raw.len() > 320
        || authority
            .strip_suffix('/')
            .unwrap_or(authority)
            .contains('/')
        || raw.contains(char::is_control)
        || raw.contains(['@', '\\', '?', '#'])
        || raw.contains(char::is_whitespace)
    {
        return Err(Error::Configuration);
    }
    let url = Url::parse(raw).map_err(|_| Error::Configuration)?;
    let local = match url.host().ok_or(Error::Configuration)? {
        Host::Domain(name) => name == "localhost",
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
    };
    if !(url.scheme() == "https" || (url.scheme() == "http" && local))
        || url.as_str().len() > 320
        || url.port() == Some(0)
        || url.path() != "/"
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::Configuration);
    }
    Ok(url)
}

fn insert(entries: &mut Services, name: &str, raw: &str) -> Result<()> {
    validate_name(name)?;
    entries
        .entry(name.to_owned())
        .or_default()
        .insert(origin(raw)?);
    Ok(())
}

impl Discovery {
    /// Sem URL Redis nem ARARA_SERVICES, a descoberta fica desativada.
    pub fn from_env() -> Result<Option<Self>> {
        let url = setting("ARARA_DISCOVERY_URL")?;
        let services = setting("ARARA_SERVICES")?;
        let cfg = setting("ARARA_RESILIENCE")?;
        let tls = [
            setting("ARARA_MTLS_CA")?,
            setting("ARARA_MTLS_CERT")?,
            setting("ARARA_MTLS_KEY")?,
        ];
        if url.is_none() && services.is_none() {
            if cfg.is_some()
                || tls.iter().any(Option::is_some)
                || setting("ARARA_SERVICE_NAME")?.is_some()
                || setting("ARARA_SERVICE_URL")?.is_some()
                || setting("ARARA_SERVICE_TTL_SECONDS")?.is_some()
            {
                return Err(Error::Configuration);
            }
            return Ok(None);
        }
        let prefix = setting("ARARA_DISCOVERY_PREFIX")?.unwrap_or_else(|| "arara".into());
        let mut discovery = Self::new(
            url.as_deref(),
            &prefix,
            services.as_deref(),
            CircuitPolicy::default(),
        )?;
        if let Some(raw) = cfg {
            discovery = discovery.with_resilience(&raw)?;
        }
        match tls {
            [None, None, None] => {}
            [Some(ca), Some(cert), Some(key)] => {
                let read = |path| std::fs::read(path).map_err(|_| Error::Tls);
                discovery = discovery.with_mtls(&read(ca)?, &read(cert)?, &read(key)?)?;
            }
            _ => return Err(Error::Tls),
        }
        Ok(Some(discovery))
    }

    /// `services` aceita pares separados por vírgula. Repita o nome para
    /// fornecer várias origens, como `api=https://a.example,api=https://b.example`.
    pub fn new(
        redis_url: Option<&str>,
        prefix: &str,
        services: Option<&str>,
        policy: CircuitPolicy,
    ) -> Result<Self> {
        let registry = redis_url
            .map(|url| Registry::new(url, prefix))
            .transpose()?;
        let mut fixed = Services::new();
        if let Some(services) = services {
            for entry in services.split(',') {
                let (name, url) = entry.trim().split_once('=').ok_or(Error::Configuration)?;
                insert(&mut fixed, name, url)?;
            }
        }
        if registry.is_none() && fixed.is_empty() {
            return Err(Error::Configuration);
        }
        let client = client::build(None)?;
        Ok(Self {
            registry,
            fixed: Arc::new(fixed),
            client,
            policies: Arc::default(),
            policy,
            routes: Arc::default(),
        })
    }

    /// Registra uma origem por 1 a 3600 segundos no Redis.
    pub async fn register(&self, name: &str, url: &str, ttl_seconds: u64) -> Result<Lease> {
        validate_name(name)?;
        self.registry
            .as_ref()
            .ok_or(Error::Configuration)?
            .register(name, &origin(url)?, ttl_seconds)
            .await
    }

    /// Se nome e URL estiverem presentes, registra o serviço e inicia renovações.
    pub async fn start_registration_from_env(&self) -> Result<Option<Registration>> {
        let name = setting("ARARA_SERVICE_NAME")?;
        let url = setting("ARARA_SERVICE_URL")?;
        let ttl = setting("ARARA_SERVICE_TTL_SECONDS")?;
        match (name, url) {
            (None, None) if ttl.is_none() => Ok(None),
            (Some(name), Some(url)) => {
                let ttl = ttl
                    .as_deref()
                    .unwrap_or("30")
                    .parse()
                    .map_err(|_| Error::Configuration)?;
                Ok(Some(self.register(&name, &url, ttl).await?.heartbeat()))
            }
            _ => Err(Error::Configuration),
        }
    }

    async fn services(&self) -> Result<Services> {
        let mut entries = (*self.fixed).clone();
        if let Some(redis) = &self.registry {
            redis.list(&mut entries).await?;
        }
        Ok(entries)
    }

    /// Lista as origens ativas, sem avançar a rotação.
    pub async fn lookup(&self, name: &str) -> Result<Vec<Url>> {
        validate_name(name)?;
        let entries = self.services().await?;
        Ok(entries.get(name).into_iter().flatten().cloned().collect())
    }

    pub(crate) async fn route(&self, name: &str) -> Result<(Url, CircuitBreaker)> {
        validate_name(name)?;
        let entries = self.services().await?;
        let origins = entries.get(name).ok_or(Error::NotFound)?;
        let mut routes = self.routes.lock().unwrap();
        if !routes.contains_key(name) {
            routes.retain(|service, _| entries.contains_key(service));
        }
        let route = routes.entry(name.to_owned()).or_insert_with(|| Route {
            next: 0,
            circuit: CircuitBreaker::new(self.policy),
        });
        let i = route.next % origins.len();
        route.next = i + 1;
        Ok((
            origins.iter().nth(i).unwrap().clone(),
            route.circuit.clone(),
        ))
    }

    /// Seleciona a próxima origem disponível. Para aplicar o circuito, use [Self::get].
    pub async fn resolve(&self, name: &str) -> Result<Url> {
        Ok(self.route(name).await?.0)
    }

    /// Faz um GET com rotação. Uma política explícita habilita novas
    /// tentativas para falhas transitórias, com nova escolha de origem.
    pub async fn get(&self, name: &str, path: &str) -> Result<Response> {
        if !path.starts_with('/')
            || path.starts_with("//")
            || path.contains(['\\', '?', '#'])
            || path.contains(char::is_control)
        {
            return Err(Error::Path);
        }
        match self.resilience(name) {
            None => self.get_once(name, path).await,
            Some(policy) => policy
                .retry(
                    || self.get_once(name, path),
                    |e| {
                        matches!(
                            e,
                            Error::Transport
                                | Error::Timeout
                                | Error::Server(
                                    StatusCode::BAD_GATEWAY
                                        | StatusCode::GATEWAY_TIMEOUT
                                        | StatusCode::SERVICE_UNAVAILABLE
                                )
                        )
                    },
                )
                .await
                .map_err(|e| match e {
                    Failure::Busy => Error::Busy,
                    Failure::Timeout => Error::Timeout,
                    Failure::Failed(e) => e,
                }),
        }
    }

    async fn get_once(&self, name: &str, path: &str) -> Result<Response> {
        let (mut url, circuit) = self.route(name).await?;
        // set_path conserva a autoridade mesmo com escapes no caminho.
        url.set_path(path);
        circuit
            .call(|| async {
                let request = self.client.get(url);
                #[cfg(feature = "observability")]
                let request = {
                    let mut headers = reqwest::header::HeaderMap::new();
                    crate::observability::inject_context(&mut headers);
                    request.headers(headers)
                };
                let mut res = request.send().await.map_err(|_| Error::Transport)?;
                let status = res.status();
                if status.is_server_error() {
                    return Err(Error::Server(status));
                }
                let mut body = Vec::new();
                while let Some(bytes) = res.chunk().await.map_err(|_| Error::Transport)? {
                    if bytes.len() > BODY_LIMIT - body.len() {
                        return Ok(Err(Error::BodyLimit));
                    }
                    body.extend_from_slice(&bytes);
                }
                Ok(Ok(Response { status, body }))
            })
            .await
            .map_err(|e| match e {
                CallError::Open => Error::Open,
                CallError::Timeout => Error::Timeout,
                CallError::Failed(e) => e,
            })?
    }

    /// Visão para o painel autenticado, sem URLs, credenciais ou identificadores de lease.
    pub async fn snapshot(&self) -> Result<Vec<ServiceStatus>> {
        let entries = self.services().await?;
        let routes = self.routes.lock().unwrap();
        Ok(entries
            .into_iter()
            .map(|(name, origins)| {
                let snapshot = routes.get(&name).map(|route| route.circuit.snapshot());
                ServiceStatus {
                    name,
                    instances: origins.len(),
                    state: snapshot.map_or("closed", |s| s.state.as_str()).into(),
                    failures: snapshot.map_or(0, |s| s.failures),
                }
            })
            .collect())
    }
}

#[cfg(test)]
mod tests;
