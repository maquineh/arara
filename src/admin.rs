//! Arara Admin. A página é pública e vazia. Dados e comandos exigem Bearer.
//! Com Keycloak, os papéis de cliente são `arara:admin:read` e `arara:admin:write`.
//! A permissão de escrita também concede leitura. Veja `docs/admin.md`.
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
use serde_json::json;
use sha2::{Digest, Sha256};
use std::time::Instant;
use subtle::ConstantTimeEq;

#[derive(Clone)]
enum Access {
    Keycloak(Keycloak),
    Token([u8; 32]),
}

#[derive(Clone)]
pub struct Admin {
    name: String,
    started: Instant,
    access: Access,
    metrics: Observability,
    jobs: Option<Scheduler>,
    catalog: Option<Discovery>,
    bus: Option<EventBus>,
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
            jobs: None,
            catalog: None,
            bus: None,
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

    async fn authorize(&self, headers: &HeaderMap) -> Result<bool, Denied> {
        match &self.access {
            Access::Keycloak(auth) => {
                let principal = auth.authenticate(headers).await?;
                let write = principal.has_client_role("arara:admin:write");
                if !write && !principal.has_client_role("arara:admin:read") {
                    return Err(Denied::Forbidden);
                }
                Ok(write)
            }
            Access::Token(expected) => {
                let token = bearer(headers).ok_or(Denied::Unauthorized)?;
                let actual: [u8; 32] = Sha256::digest(token.as_bytes()).into();
                bool::from(expected.ct_eq(&actual))
                    .then_some(true)
                    .ok_or(Denied::Unauthorized)
            }
        }
    }

    /// Registra as rotas absolutas `/admin`, `/admin/api/*` e os assets locais.
    pub fn router(self) -> Router {
        Router::new()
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
                        include_str!("admin/app.js"),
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
            .route("/admin/api/cron/{name}/{action}", post(change))
            .with_state(self)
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
    let write = state.authorize(&headers).await?;
    let (discovery, services) = match &state.catalog {
        Some(d) => match d.snapshot().await {
            Ok(list) => ("ready", list),
            Err(_) => ("unavailable", vec![]),
        },
        None => ("disabled", vec![]),
    };
    let snapshot = json!({
        "service": state.name,
        "version": env!("CARGO_PKG_VERSION"),
        "uptime": state.started.elapsed().as_secs(),
        "write": write,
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
    if !state.authorize(&headers).await? {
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
