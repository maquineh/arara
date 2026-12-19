//! Auditoria HTTP e trilha transacional do CRUD.
//!
//! [Audit::install] adiciona um [AuditRequest] por requisição e observa o
//! status final. Só uma identidade já autorizada pode ser vinculada à trilha.
//! O log de acesso registra também tentativas sem autorização ou com erro.

mod sql;
pub use sql::{AuditEntry, AuditLog};

use crate::{
    App, Inject, Router,
    orm::{Error, Result},
};
use axum::{
    extract::{MatchedPath, Request},
    http::{Method, StatusCode},
    middleware::{Next, from_fn},
};
use hmac::{Hmac, Mac};
use serde::Serialize;
use sha2::Sha256;
use std::{
    collections::{HashMap, HashSet},
    env,
    fmt::Write as _,
    io::Write as _,
    sync::{Arc, OnceLock},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// Metadados da resposta HTTP. O único caminho aceito é o padrão cadastrado.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct AccessRecord {
    pub event: &'static str,
    pub request_id: String,
    pub created_ms: i64,
    pub elapsed_ms: u64,
    pub method: &'static str,
    pub route: String,
    pub action: &'static str,
    pub status: u16,
    pub outcome: &'static str,
    pub tenant_id: Option<String>,
    pub actor_id: Option<String>,
}

type Sink = dyn Fn(AccessRecord) + Send + Sync;

struct Registry {
    logs: HashMap<String, AuditLog>,
    mac: Hmac<Sha256>,
}

/// Registro de destinos SQL e saída dos acessos HTTP. Clones compartilham a chave.
#[derive(Clone)]
pub struct Audit {
    registry: Arc<Registry>,
    sink: Arc<Sink>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn emit(record: AccessRecord) {
    if let Ok(line) = serde_json::to_string(&record)
        && writeln!(std::io::stderr().lock(), "{line}").is_err()
    {
        tracing::error!("não foi possível emitir a auditoria HTTP");
    }
}

impl Audit {
    /// Lê ARARA_AUDIT_KEY apenas na inicialização do servidor.
    pub fn from_env(logs: Vec<AuditLog>) -> Result<Self> {
        let key = env::var("ARARA_AUDIT_KEY")
            .map_err(|_| Error::Invalid("ARARA_AUDIT_KEY ausente ou inválida"))?;
        Self::new(logs, key.as_bytes())
    }

    /// Habilita escrita transacional. Um schema pode pertencer a um único tenant.
    pub fn new(logs: Vec<AuditLog>, key: &[u8]) -> Result<Self> {
        if logs.is_empty() {
            return Err(Error::Invalid("faltam destinos SQL para auditoria"));
        }
        let mut registry = Self::registry(key)?;
        let mut schemas = HashSet::new();
        for log in logs {
            if !schemas.insert(log.schema_name().map(str::to_ascii_lowercase))
                || registry.logs.insert(log.tenant().to_owned(), log).is_some()
            {
                return Err(Error::Invalid("schema ou tenant repetido na auditoria"));
            }
        }
        Ok(Self {
            registry: Arc::new(registry),
            sink: Arc::new(emit),
        })
    }

    /// Habilita somente o log de acesso em aplicações sem trilha SQL.
    pub fn http(key: &[u8]) -> Result<Self> {
        Ok(Self {
            registry: Arc::new(Self::registry(key)?),
            sink: Arc::new(emit),
        })
    }

    fn registry(key: &[u8]) -> Result<Registry> {
        if key.len() < 32 || key.iter().all(u8::is_ascii_whitespace) {
            return Err(Error::Invalid("ARARA_AUDIT_KEY exige pelo menos 32 bytes"));
        }
        let mac =
            Hmac::new_from_slice(key).map_err(|_| Error::Invalid("ARARA_AUDIT_KEY inválida"))?;
        Ok(Registry {
            logs: HashMap::new(),
            mac,
        })
    }

    /// Substitui a saída JSON em stderr. Use uma função breve, por exemplo
    /// para enviar a um canal local com capacidade limitada.
    #[must_use]
    pub fn with_sink(mut self, sink: impl Fn(AccessRecord) + Send + Sync + 'static) -> Self {
        self.sink = Arc::new(sink);
        self
    }

    /// Instala uma única camada, inclusive sobre timeouts e rejeições prévias.
    pub fn install(&self, mut app: App) -> App {
        app.audit = Some(self.clone());
        app
    }

    pub(crate) fn layer(self, router: Router) -> Router {
        router.layer(from_fn(move |mut req: Request, next: Next| {
            let audit = self.clone();
            async move {
                let started = Instant::now();
                let (method, action) = match *req.method() {
                    Method::GET => ("GET", "read"),
                    Method::HEAD => ("HEAD", "read"),
                    Method::POST => ("POST", "write"),
                    Method::PUT => ("PUT", "write"),
                    Method::PATCH => ("PATCH", "write"),
                    Method::DELETE => ("DELETE", "delete"),
                    Method::OPTIONS => ("OPTIONS", "options"),
                    _ => ("OTHER", "other"),
                };
                let route = req
                    .extensions()
                    .get::<MatchedPath>()
                    .map_or("<fallback>", MatchedPath::as_str)
                    .to_owned();
                // A camada envelope substituiu qualquer valor fornecido pelo cliente.
                let ctx = Inject::new(AuditRequest {
                    registry: audit.registry,
                    request_id: req.headers()["x-request-id"]
                        .to_str()
                        .expect("id interno hexadecimal")
                        .to_owned(),
                    method,
                    identity: OnceLock::new(),
                });
                req.extensions_mut().insert(ctx.clone());
                let response = next.run(req).await;
                let status = response.status();
                let identity = ctx.identity.get();
                let record = AccessRecord {
                    event: "arara.http.access",
                    request_id: ctx.request_id.clone(),
                    created_ms: now(),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    method,
                    route,
                    action,
                    status: status.as_u16(),
                    outcome: match status {
                        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => "denied",
                        StatusCode::TOO_MANY_REQUESTS => "limited",
                        _ if status.is_server_error() => "error",
                        _ if status.is_client_error() => "rejected",
                        _ => "success",
                    },
                    tenant_id: identity.map(|id| id.tenant_id.clone()),
                    actor_id: identity.map(|id| id.actor_id.clone()),
                };
                (audit.sink)(record);
                response
            }
        }))
    }
}

struct Identity {
    tenant_id: String,
    actor_id: String,
}

/// Extraia com `Inject<AuditRequest>`. Os handlers CRUD já associam a
/// identidade validada pelo Keycloak. Em handlers próprios chame [Self::identify].
pub struct AuditRequest {
    registry: Arc<Registry>,
    request_id: String,
    method: &'static str,
    identity: OnceLock<Identity>,
}

fn valid_label(text: &str) -> bool {
    (1..=128).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

impl AuditRequest {
    /// Associa uma única vez o tenant autorizado e a identidade verificada.
    /// O chamador já deve ter validado as permissões e o vínculo com o schema.
    /// Nunca use valores de cabeçalhos, tokens ou credenciais como identidade.
    pub fn identify(&self, tenant: &str, schema: Option<&str>, principal: &str) -> Result<()> {
        if !valid_label(tenant) || principal.is_empty() {
            return Err(Error::Invalid("identidade de auditoria inválida"));
        }
        if !self.registry.logs.is_empty()
            && self
                .registry
                .logs
                .get(tenant)
                .is_none_or(|log| log.schema_name() != schema)
        {
            return Err(Error::Invalid("tenant ou schema fora da auditoria"));
        }
        let mut mac = self.registry.mac.clone();
        mac.update(b"arara.audit.actor.v1\0");
        mac.update(tenant.as_bytes());
        mac.update(b"\0");
        mac.update(principal.as_bytes());
        let mut actor_id = String::with_capacity(64);
        for byte in mac.finalize().into_bytes() {
            write!(actor_id, "{byte:02x}").expect("escrita em String");
        }
        self.identity
            .set(Identity {
                tenant_id: tenant.to_owned(),
                actor_id,
            })
            .map_err(|_| Error::Invalid("identidade de auditoria já vinculada"))
    }

    #[cfg(feature = "crud")]
    pub(crate) fn transactional(&self) -> bool {
        !self.registry.logs.is_empty()
    }
}
