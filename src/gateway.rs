//! Proxy HTTP para APIs com descoberta, autorização por rota e circuito por serviço.
//! Registre com `App::merge(gateway.router())`. Veja `docs/gateway.md`.

use crate::{
    circuit::CallError,
    discovery::Discovery,
    keycloak::{Denied, Keycloak},
    observability::inject_context,
};
use crate::{flags::Flags, resilience::Failure as PolicyError};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Version, header},
    response::{IntoResponse, Response},
    routing::any,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    env,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::time::timeout;

const LIMIT: usize = 2 * 1024 * 1024;
const MAX_URI: usize = 8192;
const ROUTES: &str = "ARARA_GATEWAY_ROUTES";

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("configuração ARARA_GATEWAY_ROUTES inválida")]
    Configuration,
    #[error("o gateway exige ARARA_SERVICES ou ARARA_DISCOVERY_URL")]
    MissingDiscovery,
    #[error("rota protegida exige Keycloak")]
    MissingAuth,
    #[error("prefixos de gateway sobrepostos")]
    Overlap,
    #[error("falha ao criar o cliente HTTP do gateway")]
    Client,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    prefix: String,
    service: String,
    methods: Vec<String>,
    #[serde(default)]
    upstream_path: String,
    role: Option<String>,
    flag: Option<String>,
    #[serde(default)]
    public: bool,
    #[serde(default)]
    forward_bearer: bool,
    #[serde(default)]
    tenant: bool,
}

struct Route {
    rule: Rule,
    requests: AtomicU64,
    errors: AtomicU64,
    denied: AtomicU64,
}

/// Contadores locais. Os erros são respostas 5xx e as recusas são 401 e 403.
#[derive(Debug, Serialize)]
pub struct RouteStatus {
    pub prefix: String,
    pub service: String,
    pub requests: u64,
    pub errors: u64,
    pub denied: u64,
    pub protected: bool,
}

struct Inner {
    routes: Vec<Route>,
    discovery: Discovery,
    auth: Option<Keycloak>,
    flags: Flags,
}

#[derive(Clone)]
pub struct Gateway(Arc<Inner>);

fn valid_segment(part: &str) -> bool {
    !part.is_empty()
        && !matches!(part, "." | "..")
        && part
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-~".contains(&c))
}

fn valid_base(path: &str) -> bool {
    path.len() <= 256
        && path
            .strip_prefix('/')
            .is_some_and(|s| s.split('/').all(valid_segment))
}

fn reserved(path: &str) -> bool {
    let first = path.split('/').nth(1).unwrap_or("");
    ["admin", "metrics", "gateway"]
        .iter()
        .any(|s| first.eq_ignore_ascii_case(s))
}

fn overlap(a: &str, b: &str) -> bool {
    a.strip_prefix(b)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

impl Rule {
    fn validate(&self) -> Result<(), Error> {
        let mut methods = HashSet::new();
        if !self.prefix.starts_with("/gateway/")
            || !valid_base(&self.prefix)
            || (!self.upstream_path.is_empty()
                && (!valid_base(&self.upstream_path) || reserved(&self.upstream_path)))
            || self.service.len() > 63
            || !self
                .service
                .starts_with(|c: char| c.is_ascii_alphanumeric())
            || !self
                .service
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            || self.methods.is_empty()
            || self.methods.iter().any(|m| {
                !matches!(
                    m.as_str(),
                    "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE"
                ) || !methods.insert(m)
            })
            || self
                .flag
                .as_ref()
                .is_some_and(|key| !crate::flags::valid_name(key))
            || self.public == self.role.is_some()
            || self.role.as_ref().is_some_and(|role| {
                !(1..=128).contains(&role.len())
                    || role.trim() != role
                    || role.contains(char::is_control)
            })
            || (self.public && (self.forward_bearer || self.tenant))
        {
            return Err(Error::Configuration);
        }
        Ok(())
    }

    fn target(&self, path: &str) -> Result<String, StatusCode> {
        let tail = path
            .strip_prefix(&self.prefix)
            .ok_or(StatusCode::BAD_REQUEST)?;
        // Não passar caminhos ambíguos ao normalizador de URL do cliente HTTP.
        if !tail.is_empty()
            && (!tail.starts_with('/')
                || tail.contains("//")
                || !tail.trim_matches('/').split('/').all(valid_segment) && tail != "/")
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        let path = format!("{}{tail}", self.upstream_path);
        if reserved(&path) {
            return Err(StatusCode::NOT_FOUND);
        }
        Ok(if path.is_empty() { "/".into() } else { path })
    }
}

impl Gateway {
    /// Sem `ARARA_GATEWAY_ROUTES`, não há proxy. A variável contém um array JSON.
    pub fn from_env(
        auth: Option<Keycloak>,
        discovery: Option<Discovery>,
    ) -> Result<Option<Self>, Error> {
        let Some(raw) = env::var_os(ROUTES) else {
            return Ok(None);
        };
        let raw = raw.to_str().ok_or(Error::Configuration)?;
        let flags = Flags::from_env().map_err(|_| Error::Configuration)?;
        Self::with_flags(auth, discovery.ok_or(Error::MissingDiscovery)?, raw, flags).map(Some)
    }

    /// Cada prefixo exige um papel de cliente ou a opção explícita `public: true`.
    /// Exemplo: `[{"prefix":"/gateway/catalogo","service":"produtos","methods":["GET"],"public":true}]`.
    pub fn from_json(
        auth: Option<Keycloak>,
        discovery: Discovery,
        raw: &str,
    ) -> Result<Self, Error> {
        Self::with_flags(auth, discovery, raw, Flags::default())
    }

    /// As regras podem exigir uma flag adicional, avaliada após a autorização.
    pub fn with_flags(
        auth: Option<Keycloak>,
        discovery: Discovery,
        raw: &str,
        flags: Flags,
    ) -> Result<Self, Error> {
        if raw.len() > 64 * 1024 {
            return Err(Error::Configuration);
        }
        let rules: Vec<Rule> = serde_json::from_str(raw).map_err(|_| Error::Configuration)?;
        if !(1..=128).contains(&rules.len()) {
            return Err(Error::Configuration);
        }
        let mut routes: Vec<Route> = Vec::with_capacity(rules.len());
        for rule in rules {
            rule.validate()?;
            if rule.role.is_some() && auth.is_none() {
                return Err(Error::MissingAuth);
            }
            if routes.iter().any(|r| {
                overlap(&r.rule.prefix, &rule.prefix) || overlap(&rule.prefix, &r.rule.prefix)
            }) {
                return Err(Error::Overlap);
            }
            routes.push(Route {
                rule,
                requests: AtomicU64::new(0),
                errors: AtomicU64::new(0),
                denied: AtomicU64::new(0),
            });
        }
        Ok(Self(Arc::new(Inner {
            routes,
            discovery,
            auth,
            flags,
        })))
    }

    pub fn flags(&self) -> &Flags {
        &self.0.flags
    }

    pub fn snapshot(&self) -> Vec<RouteStatus> {
        self.0
            .routes
            .iter()
            .map(|r| RouteStatus {
                prefix: r.rule.prefix.clone(),
                service: r.rule.service.clone(),
                requests: r.requests.load(Relaxed),
                errors: r.errors.load(Relaxed),
                denied: r.denied.load(Relaxed),
                protected: r.rule.role.is_some(),
            })
            .collect()
    }

    /// Registra apenas os prefixos declarados. O caminho das métricas é um
    /// padrão estático, independentemente do número de IDs encaminhados.
    pub fn router(&self) -> Router {
        let mut router = Router::new();
        for (index, route) in self.0.routes.iter().enumerate() {
            let gw = self.clone();
            let handler = any(move |req: Request| async move { gw.handle(index, req).await });
            let prefix = &route.rule.prefix;
            router = router
                .route(prefix, handler.clone())
                .route(&format!("{prefix}/"), handler.clone())
                .route(&format!("{prefix}/{{*path}}"), handler);
        }
        router
    }

    async fn handle(&self, index: usize, req: Request) -> Response {
        let route = &self.0.routes[index];
        route.requests.fetch_add(1, Relaxed);
        let rule = &route.rule;
        let mut response = if !rule.methods.iter().any(|m| m == req.method().as_str()) {
            (
                StatusCode::METHOD_NOT_ALLOWED,
                [(header::ALLOW, rule.methods.join(", "))],
            )
                .into_response()
        } else {
            match self.proxy(rule, req).await {
                Ok(response) => response,
                Err(error) => error.into_response(),
            }
        };
        let status = response.status();
        if status.is_server_error() {
            route.errors.fetch_add(1, Relaxed);
        }
        if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            route.denied.fetch_add(1, Relaxed);
        }
        let headers = response.headers_mut();
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("sandbox; default-src 'none'; frame-ancestors 'none'"),
        );
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        response
    }

    async fn proxy(&self, rule: &Rule, req: Request) -> Result<Response, Failure> {
        let (parts, body) = req.into_parts();
        let source = &parts.headers;
        if parts
            .uri
            .path_and_query()
            .is_some_and(|s| s.as_str().len() > MAX_URI)
        {
            return Err(StatusCode::URI_TOO_LONG.into());
        }
        let path = rule.target(parts.uri.path())?;
        let mut headers = request_headers(source, parts.version)?;
        let allowed = |tenant, subject| {
            rule.flag
                .as_deref()
                .is_none_or(|key| self.0.flags.enabled(key, tenant, subject))
        };
        if let Some(role) = &rule.role {
            let auth = self.0.auth.as_ref().ok_or(Denied::Unauthorized)?;
            let user = auth.authorize_client(source, role).await?;
            if rule.forward_bearer {
                let mut value = source
                    .get(header::AUTHORIZATION)
                    .ok_or(Denied::Unauthorized)?
                    .clone();
                value.set_sensitive(true);
                headers.insert(header::AUTHORIZATION, value);
            }
            let tenant = if rule.tenant {
                let tenant = tenant_id(source)?;
                if !user.has_client_role(&format!("tenant:{tenant}")) {
                    return Err(Denied::Forbidden.into());
                }
                headers.insert("x-tenant-id", source["x-tenant-id"].clone());
                Some(tenant)
            } else {
                None
            };
            if !allowed(tenant, Some(&user.sub)) {
                return Err(StatusCode::NOT_FOUND.into());
            }
        } else if !allowed(None, None) {
            return Err(StatusCode::NOT_FOUND.into());
        }
        let body = timeout(Duration::from_secs(10), to_bytes(body, LIMIT))
            .await
            .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
            .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
        if matches!(parts.method, Method::GET | Method::HEAD) && !body.is_empty() {
            return Err(StatusCode::BAD_REQUEST.into());
        }
        inject_context(&mut headers);
        let discovery = &self.0.discovery;
        let attempt = || async {
            let (mut url, circuit) = discovery
                .route(&rule.service)
                .await
                .map_err(|_| CallError::Open)?;
            url.set_path(&path);
            url.set_query(parts.uri.query());
            let request = discovery
                .client
                .request(parts.method.clone(), url)
                .headers(headers.clone())
                .body(body.clone());
            circuit.call(|| forward(request)).await
        };
        let result = match discovery.resilience(&rule.service) {
            None => attempt().await,
            Some(policy) => {
                let outcome = if matches!(parts.method, Method::GET | Method::HEAD) {
                    policy
                        .retry(attempt, |error| {
                            matches!(
                                error,
                                CallError::Timeout
                                    | CallError::Failed(
                                        StatusCode::BAD_GATEWAY
                                            | StatusCode::SERVICE_UNAVAILABLE
                                            | StatusCode::GATEWAY_TIMEOUT
                                    )
                            )
                        })
                        .await
                } else {
                    policy.once(attempt).await
                };
                match outcome {
                    Ok(response) => Ok(response),
                    Err(PolicyError::Busy) => return Err(StatusCode::SERVICE_UNAVAILABLE.into()),
                    Err(PolicyError::Timeout) => return Err(StatusCode::GATEWAY_TIMEOUT.into()),
                    Err(PolicyError::Failed(e)) => Err(e),
                }
            }
        };
        result.map_err(|e| {
            Failure::Status(match e {
                CallError::Timeout => StatusCode::GATEWAY_TIMEOUT,
                CallError::Open => StatusCode::SERVICE_UNAVAILABLE,
                CallError::Failed(status) => status,
            })
        })
    }
}

enum Failure {
    Status(StatusCode),
    Authorization(Denied),
}

impl From<StatusCode> for Failure {
    fn from(status: StatusCode) -> Self {
        Self::Status(status)
    }
}

impl From<Denied> for Failure {
    fn from(denied: Denied) -> Self {
        Self::Authorization(denied)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        match self {
            Self::Status(status) => status.into_response(),
            Self::Authorization(denied) => denied.into_response(),
        }
    }
}

fn tenant_id(headers: &HeaderMap) -> Result<&str, StatusCode> {
    let mut values = headers.get_all("x-tenant-id").iter();
    let id = values
        .next()
        .and_then(|v| v.to_str().ok())
        .ok_or(StatusCode::BAD_REQUEST)?;
    if values.next().is_some()
        || id.len() > 63
        || matches!(id, "read" | "write" | "delete")
        || !id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(id)
}

// RFC 9110, seção 7.6.1. Toda opção citada em Connection pertence ao salto local.
// Além de remover essas opções, começamos com um mapa vazio nas duas direções.
fn selected(source: &HeaderMap, allowed: &[&'static str]) -> Result<HeaderMap, ()> {
    let mut local = HashSet::new();
    for value in source.get_all(header::CONNECTION) {
        for name in value
            .to_str()
            .map_err(|_| ())?
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let key = HeaderName::from_bytes(name.as_bytes()).map_err(|_| ())?;
            if matches!(
                key.as_str(),
                "authorization" | "x-tenant-id" | "content-type"
            ) {
                return Err(());
            }
            local.insert(key);
        }
    }
    let mut headers = HeaderMap::new();
    for &name in allowed {
        let key = HeaderName::from_static(name);
        if !local.contains(&key) {
            for value in source.get_all(&key) {
                headers.append(key.clone(), value.clone());
            }
        }
    }
    Ok(headers)
}

fn request_headers(source: &HeaderMap, version: Version) -> Result<HeaderMap, StatusCode> {
    if source.contains_key(header::UPGRADE)
        || (source.contains_key(header::TRANSFER_ENCODING)
            && source.contains_key(header::CONTENT_LENGTH))
        || source.get_all(header::CONTENT_TYPE).iter().count() > 1
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    if source.contains_key(header::CONTENT_ENCODING) {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let mut headers = selected(
        source,
        &[
            "accept",
            "accept-language",
            "content-type",
            "if-match",
            "if-none-match",
            "if-modified-since",
            "if-unmodified-since",
            "idempotency-key",
        ],
    )
    .map_err(|_| StatusCode::BAD_REQUEST)?;
    headers.insert(
        header::VIA,
        HeaderValue::from_static(match version {
            Version::HTTP_2 => "2 arara",
            Version::HTTP_10 => "1.0 arara",
            _ => "1.1 arara",
        }),
    );
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    Ok(headers)
}

async fn forward(request: reqwest::RequestBuilder) -> Result<Response, StatusCode> {
    let bad = StatusCode::BAD_GATEWAY;
    let mut res = request.send().await.map_err(|_| bad)?;
    let status = res.status();
    if status.is_server_error() {
        return Err(status);
    }
    let source = res.headers();
    if status.is_informational()
        || (status.is_redirection() && status != StatusCode::NOT_MODIFIED)
        || source.contains_key(header::CONTENT_ENCODING)
        || source.get_all(header::CONTENT_TYPE).iter().count() > 1
        || source.get(header::CONTENT_TYPE).is_some_and(|v| {
            v.to_str().is_ok_and(|s| {
                s.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("text/event-stream")
            })
        })
        || res.content_length().is_some_and(|n| n > LIMIT as u64)
    {
        return Err(bad);
    }
    let headers = selected(
        source,
        &[
            "content-type",
            "etag",
            "last-modified",
            "allow",
            "retry-after",
            "x-ratelimit-limit",
            "x-ratelimit-remaining",
            "x-ratelimit-reset",
        ],
    )
    .map_err(|_| bad)?;
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| bad)? {
        if chunk.len() > LIMIT - bytes.len() {
            return Err(bad);
        }
        bytes.extend_from_slice(&chunk);
    }
    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    Ok(response)
}
