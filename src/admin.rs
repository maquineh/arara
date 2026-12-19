//! Arara Admin. A página é pública e vazia. Dados e comandos exigem Bearer.
//! Com Keycloak, os papéis de cliente são `arara:admin:read` e `arara:admin:write`.
//! A permissão de escrita também concede leitura. Veja `docs/admin.md`.
mod cluster;
use crate::{
    cron::{self, Scheduler},
    discovery::Discovery,
    events::EventBus,
    keycloak::{Denied, Keycloak, bearer},
    observability::Observability,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use cluster::Cluster;
pub use cluster::ClusterError;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::time::Instant;
use subtle::ConstantTimeEq;

#[derive(Clone)]
enum Access {
    Keycloak(Keycloak),
    Token([u8; 32]),
}

struct Permissions {
    write: bool,
    replay: bool,
}

#[derive(Clone)]
pub struct Admin {
    name: String,
    started: Instant,
    access: Access,
    metrics: Observability,
    cluster: Option<Cluster>,
    jobs: Option<Scheduler>,
    catalog: Option<Discovery>,
    bus: Option<EventBus>,
    #[cfg(feature = "gateway")]
    gateway: Option<crate::gateway::Gateway>,
    #[cfg(feature = "grpc")]
    grpc: Option<crate::grpc::GrpcMonitor>,
    #[cfg(feature = "durable")]
    durable: Option<crate::durable::DurableBus>,
    #[cfg(feature = "outbox")]
    outbox: Option<crate::outbox::Dispatcher>,
    #[cfg(feature = "saga")]
    sagas: Option<crate::saga::SagaStore>,
}

#[derive(Debug, thiserror::Error)]
#[error("use um token administrativo de 32 a 256 caracteres ASCII alfanuméricos, '-' ou '_'")]
pub struct InvalidToken;

impl Admin {
    fn new(name: &str, access: Access, metrics: Observability) -> Self {
        Self {
            name: name.to_owned(),
            started: Instant::now(),
            access,
            metrics,
            cluster: None,
            jobs: None,
            catalog: None,
            bus: None,
            #[cfg(feature = "gateway")]
            gateway: None,
            #[cfg(feature = "grpc")]
            grpc: None,
            #[cfg(feature = "durable")]
            durable: None,
            #[cfg(feature = "outbox")]
            outbox: None,
            #[cfg(feature = "saga")]
            sagas: None,
        }
    }

    pub fn keycloak(name: &str, auth: Keycloak, metrics: Observability) -> Self {
        Self::new(name, Access::Keycloak(auth), metrics)
    }

    /// Para aplicações isoladas. Use segredo aleatório próprio e transporte seguro.
    /// O comando `serve` das APIs geradas só aceita Keycloak.
    pub fn with_token(
        name: &str,
        token: &str,
        metrics: Observability,
    ) -> Result<Self, InvalidToken> {
        if !(32..=256).contains(&token.len())
            || !token
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
        {
            return Err(InvalidToken);
        }
        Ok(Self::new(
            name,
            Access::Token(Sha256::digest(token.as_bytes()).into()),
            metrics,
        ))
    }

    #[must_use]
    pub fn scheduler(mut self, jobs: Scheduler) -> Self {
        self.jobs = Some(jobs);
        self
    }

    #[must_use]
    pub fn discovery(mut self, discovery: Discovery) -> Self {
        self.catalog = Some(discovery);
        self
    }

    #[must_use]
    pub fn event_bus(mut self, bus: EventBus) -> Self {
        self.bus = Some(bus);
        self
    }

    #[cfg(feature = "gateway")]
    #[must_use]
    pub fn gateway(mut self, value: crate::gateway::Gateway) -> Self {
        self.gateway = Some(value);
        self
    }

    #[cfg(feature = "grpc")]
    #[must_use]
    pub fn grpc(mut self, value: crate::grpc::GrpcMonitor) -> Self {
        self.grpc = Some(value);
        self
    }

    #[cfg(feature = "durable")]
    #[must_use]
    pub fn durable(mut self, value: crate::durable::DurableBus) -> Self {
        self.durable = Some(value);
        self
    }

    #[cfg(feature = "outbox")]
    #[must_use]
    pub fn outbox(mut self, value: crate::outbox::Dispatcher) -> Self {
        self.outbox = Some(value);
        self
    }

    #[cfg(feature = "saga")]
    #[must_use]
    pub fn sagas(mut self, value: crate::saga::SagaStore) -> Self {
        self.sagas = Some(value);
        self
    }

    async fn authorize(&self, headers: &HeaderMap) -> Result<Permissions, Denied> {
        match &self.access {
            Access::Keycloak(auth) => {
                let principal = auth.authenticate(headers).await?;
                let write = principal.has_client_role("arara:admin:write");
                if !write && !principal.has_client_role("arara:admin:read") {
                    return Err(Denied::Forbidden);
                }
                Ok(Permissions {
                    write,
                    replay: write && principal.has_client_role("arara:outbox:retry"),
                })
            }
            Access::Token(expected) => {
                let token = bearer(headers).ok_or(Denied::Unauthorized)?;
                let actual: [u8; 32] = Sha256::digest(token.as_bytes()).into();
                bool::from(expected.ct_eq(&actual))
                    .then_some(Permissions {
                        write: true,
                        replay: false,
                    })
                    .ok_or(Denied::Unauthorized)
            }
        }
    }

    async fn integrations(&self) -> serde_json::Value {
        // As consultas aos bancos têm prazos independentes. Uma indisponibilidade
        // não oculta os contadores do gateway, dos brokers ou do servidor.
        #[cfg(feature = "outbox")]
        let outbox = async {
            match &self.outbox {
                None => serde_json::Value::Null,
                Some(d) => {
                    match tokio::time::timeout(std::time::Duration::from_secs(3), d.snapshot())
                        .await
                    {
                        Ok(Ok(value)) => json!(value),
                        _ => json!({"unavailable": true}),
                    }
                }
            }
        };
        #[cfg(not(feature = "outbox"))]
        let outbox = std::future::ready(serde_json::Value::Null);
        #[cfg(feature = "saga")]
        let sagas = async {
            match &self.sagas {
                None => serde_json::Value::Null,
                Some(store) => {
                    match tokio::time::timeout(std::time::Duration::from_secs(3), store.snapshot())
                        .await
                    {
                        Ok(Ok(value)) => json!(value),
                        _ => json!({"unavailable": true}),
                    }
                }
            }
        };
        #[cfg(not(feature = "saga"))]
        let sagas = std::future::ready(serde_json::Value::Null);
        let (outbox, sagas) = tokio::join!(outbox, sagas);
        let snapshot = json!({"outbox": outbox, "sagas": sagas});
        #[cfg(any(feature = "gateway", feature = "grpc", feature = "durable"))]
        let mut snapshot = snapshot;
        #[cfg(feature = "gateway")]
        if let Some(g) = &self.gateway {
            snapshot["gateway"] = json!(g.snapshot());
        }
        #[cfg(feature = "grpc")]
        if let Some(g) = &self.grpc {
            snapshot["grpc"] = json!(g.snapshot());
        }
        #[cfg(feature = "durable")]
        if let Some(bus) = &self.durable {
            snapshot["durable"] = json!(bus.snapshot());
        }
        snapshot
    }

    /// Registra as rotas absolutas `/admin`, `/admin/api/*` e os assets locais.
    pub fn router(self) -> Router {
        let routes = Router::new()
            .route("/admin", get(page))
            .route("/admin/", get(page))
            .route(
                "/admin/app.css",
                get(async || {
                    (
                        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                        include_str!("admin/app.css"),
                    )
                }),
            )
            .route(
                "/admin/app.js",
                get(async || {
                    (
                        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                        concat!(
                            include_str!("admin/app.js"),
                            "\n",
                            include_str!("admin/operations.js"),
                            "\n",
                            include_str!("admin/cluster.js")
                        ),
                    )
                }),
            )
            .route(
                "/admin/logo.svg",
                get(async || {
                    (
                        [(header::CONTENT_TYPE, "image/svg+xml")],
                        include_str!("admin/logo.svg"),
                    )
                }),
            )
            .route("/admin/api/overview", get(overview))
            .route("/admin/api/cron/{name}/{action}", post(change));
        #[cfg(feature = "outbox")]
        let routes = routes.route("/admin/api/outbox/retry", post(retry_dead));
        routes.with_state(self)
    }
}

async fn page() -> impl IntoResponse {
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'none'",
            ),
        ],
        Html(include_str!("admin/index.html")),
    )
}

async fn overview(State(state): State<Admin>, headers: HeaderMap) -> Result<Response, Denied> {
    let access = state.authorize(&headers).await?;
    let (discovery, services) = match &state.catalog {
        Some(d) => match d.snapshot().await {
            Ok(list) => ("ready", list),
            Err(_) => ("unavailable", vec![]),
        },
        None => ("disabled", vec![]),
    };
    let cluster = async {
        match &state.cluster {
            Some(cluster) => cluster.snapshot().await,
            None => serde_json::Value::Null,
        }
    };
    let (integrations, cluster) = tokio::join!(state.integrations(), cluster);
    let snapshot = json!({
        "service": state.name,
        "version": env!("CARGO_PKG_VERSION"),
        "uptime": state.started.elapsed().as_secs(),
        "write": access.write,
        "replay": access.replay,
        "integrations": integrations,
        "cluster": cluster,
        "http": state.metrics.snapshot(),
        "discovery": discovery,
        "services": services,
        "jobs": state.jobs.as_ref().map(Scheduler::snapshot).unwrap_or_default(),
        "events": state.bus.as_ref().map(EventBus::snapshot)
    });
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(snapshot)).into_response())
}

async fn change(
    State(state): State<Admin>,
    headers: HeaderMap,
    Path((name, action)): Path<(String, String)>,
) -> Result<StatusCode, Denied> {
    if !state.authorize(&headers).await?.write {
        return Err(Denied::Forbidden);
    }
    let Some(jobs) = &state.jobs else {
        return Ok(StatusCode::NOT_FOUND);
    };
    let result = match action.as_str() {
        "pause" => jobs.pause(&name),
        "resume" => jobs.resume(&name),
        _ => return Ok(StatusCode::NOT_FOUND),
    };
    Ok(match result {
        Ok(()) => StatusCode::NO_CONTENT,
        Err(cron::Error::NotFound) => StatusCode::NOT_FOUND,
        Err(_) => StatusCode::CONFLICT,
    })
}

#[cfg(feature = "outbox")]
async fn retry_dead(State(state): State<Admin>, headers: HeaderMap) -> Result<Response, Denied> {
    if !state.authorize(&headers).await?.replay {
        return Err(Denied::Forbidden);
    }
    if headers.get("x-arara-confirm").and_then(|v| v.to_str().ok()) != Some("retry-dead") {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let Some(dispatcher) = state.outbox else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let Ok(count) = dispatcher.retry_dead().await else {
        return Ok(StatusCode::SERVICE_UNAVAILABLE.into_response());
    };
    tracing::info!(count, "eventos da outbox recolocados na fila");
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"requeued": count})),
    )
        .into_response())
}
