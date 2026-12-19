//! Métricas HTTP locais, formato Prometheus e spans OTLP por aplicação.
//!
//! `from_env` habilita `/metrics` apenas com `ARARA_METRICS_TOKEN` e exporta
//! traces apenas com `ARARA_OTLP_ENDPOINT`. Veja `docs/observability.md`.

mod metrics;
mod traces;

use std::{
    env,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use axum::{
    Router,
    extract::{MatchedPath, Request},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
};
use opentelemetry::trace::FutureExt;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::App;
use metrics::Metrics;
pub use metrics::{RouteStats, Snapshot};
use traces::Traces;
pub use traces::inject_context;

/// Estado por aplicação. Clones compartilham contadores e exportador.
#[derive(Clone)]
pub struct Observability(Arc<Inner>);

struct Inner {
    service: String,
    digest: Option<[u8; 32]>,
    traces: Option<Traces>,
    metrics: Mutex<Metrics>,
    in_flight: AtomicU64,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("nome de serviço inválido")]
    Service,
    #[error("ARARA_METRICS_TOKEN precisa de 24 a 256 caracteres ASCII alfanuméricos, '-' ou '_'")]
    Token,
    #[error("ARARA_OTLP_ENDPOINT requer HTTPS ou HTTP local, sem credenciais, query nem fragmento")]
    Endpoint,
    #[error("falha ao configurar exportação OTLP")]
    Exporter,
    #[error("erro ou tempo esgotado ao encerrar exportação OTLP")]
    Shutdown,
}

impl Observability {
    pub fn from_env(service: &str) -> Result<Self, Error> {
        let token = env::var_os("ARARA_METRICS_TOKEN")
            .map(|s| s.into_string().map_err(|_| Error::Token))
            .transpose()?;
        let endpoint = env::var_os("ARARA_OTLP_ENDPOINT")
            .map(|s| s.into_string().map_err(|_| Error::Endpoint))
            .transpose()?;
        Self::new(service, token.as_deref(), endpoint.as_deref())
    }

    /// Use `None` para desabilitar cada saída de forma independente.
    pub fn new(service: &str, token: Option<&str>, endpoint: Option<&str>) -> Result<Self, Error> {
        if !(1..=128).contains(&service.len())
            || !service
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return Err(Error::Service);
        }
        let digest = token
            .map(|value| {
                if !(24..=256).contains(&value.len())
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                {
                    return Err(Error::Token);
                }
                Ok(Sha256::digest(value).into())
            })
            .transpose()?;
        let traces = endpoint
            .map(|value| Traces::new(service, value))
            .transpose()?;
        Ok(Self(Arc::new(Inner {
            service: service.to_owned(),
            digest,
            traces,
            metrics: Mutex::default(),
            in_flight: AtomicU64::default(),
        })))
    }

    /// Instala a coleta ao redor dos filtros e limites padrão da aplicação.
    pub fn instrument(&self, mut app: App) -> App {
        app.observability = Some(self.clone());
        app
    }

    pub(crate) fn layer(&self, mut router: Router) -> Router {
        if self.0.digest.is_some() {
            let obs = self.clone();
            router = router.route(
                "/metrics",
                axum::routing::get(move |headers: HeaderMap| async move { obs.scrape(headers) }),
            );
        }
        let obs = self.clone();
        router.layer(from_fn(move |request, next| {
            let obs = obs.clone();
            async move { obs.observe(request, next).await }
        }))
    }

    async fn observe(&self, request: Request, next: Next) -> Response {
        let route = request
            .extensions()
            .get::<MatchedPath>()
            .map_or("<fallback>", MatchedPath::as_str);
        if matches!(route, "/metrics" | "/admin") || route.starts_with("/admin/") {
            return next.run(request).await;
        }
        let route = if route.len() <= 256 { route } else { "<long>" }.to_owned();
        let method = match *request.method() {
            Method::GET => "GET",
            Method::HEAD => "HEAD",
            Method::POST => "POST",
            Method::PUT => "PUT",
            Method::PATCH => "PATCH",
            Method::DELETE => "DELETE",
            Method::OPTIONS => "OPTIONS",
            Method::TRACE => "TRACE",
            Method::CONNECT => "CONNECT",
            _ => "_OTHER",
        };
        let start = Instant::now();
        self.0.in_flight.fetch_add(1, Ordering::Relaxed);
        let _guard = Active(&self.0.in_flight);
        let response = if let Some(traces) = &self.0.traces {
            let context = traces.start(request.headers(), method, &route);
            let response = next.run(request).with_context(context.clone()).await;
            Traces::finish(&context, response.status());
            response
        } else {
            next.run(request).await
        };
        let elapsed = start.elapsed();
        self.0
            .metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record(method, route, response.status().is_server_error(), elapsed);
        response
    }

    fn scrape(&self, headers: HeaderMap) -> Response {
        let mut values = headers.get_all(header::AUTHORIZATION).iter();
        let valid = values
            .next()
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map(|(_, token)| token.trim_start_matches(' '))
            .filter(|v| v.len() <= 256 && values.next().is_none())
            .zip(self.0.digest)
            .is_some_and(|(v, digest)| bool::from(digest.ct_eq(&Sha256::digest(v))));
        if !valid {
            return (
                StatusCode::UNAUTHORIZED,
                [
                    (header::WWW_AUTHENTICATE, "Bearer"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
            )
                .into_response();
        }
        // Libere a trava antes de formatar o histograma.
        let metrics = self
            .0
            .metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        (
            [
                (
                    header::CONTENT_TYPE,
                    "text/plain; version=0.0.4; charset=utf-8",
                ),
                (header::CACHE_CONTROL, "no-store"),
            ],
            metrics.render(&self.0.service, self.0.in_flight.load(Ordering::Relaxed)),
        )
            .into_response()
    }

    pub fn snapshot(&self) -> Snapshot {
        self.0
            .metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot(self.0.in_flight.load(Ordering::Relaxed))
    }

    /// Chame uma vez, após a última requisição, para enviar os spans pendentes.
    pub async fn shutdown(&self) -> Result<(), Error> {
        if let Some(traces) = &self.0.traces {
            traces.shutdown().await?;
        }
        Ok(())
    }
}

struct Active<'a>(&'a AtomicU64);

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}
