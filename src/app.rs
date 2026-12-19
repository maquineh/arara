//! Rotas curtas e filtros globais sobre Axum e Tower.

use std::{
    future::Future,
    io,
    time::{Duration, Instant},
};

use axum::{
    Router,
    extract::{DefaultBodyLimit, MatchedPath, Request},
    handler::Handler,
    http::{Extensions, HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Version, header},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
    routing,
};
use tower_http::{
    catch_panic::CatchPanicLayer,
    compression::{
        CompressionLayer,
        predicate::{DefaultPredicate, Predicate},
    },
    cors::CorsLayer,
    limit::RequestBodyLimitLayer,
    timeout::TimeoutLayer,
};
use url::Url;

type Filter = Box<dyn FnOnce(Router) -> Router + Send>;

/// Construtor de aplicações. Os filtros são globais, mesmo para rotas
/// registradas depois deles, e são montados ao chamar `into_router` ou `run`.
#[must_use]
pub struct App {
    #[cfg(feature = "audit")]
    pub(crate) audit: Option<crate::audit::Audit>,
    #[cfg(feature = "observability")]
    pub(crate) observability: Option<crate::observability::Observability>,
    router: Router,
    filters: Vec<Filter>,
    origins: Vec<HeaderValue>,
    body_limit: usize,
    timeout: Duration,
}

impl Default for App {
    fn default() -> Self {
        Self {
            #[cfg(feature = "observability")]
            observability: None,
            #[cfg(feature = "audit")]
            audit: None,
            router: Router::new(),
            filters: Vec::new(),
            origins: Vec::new(),
            body_limit: 2 * 1024 * 1024,
            timeout: Duration::from_secs(30),
        }
    }
}

// Traduz apenas segmentos completos. Preserva a sintaxe nativa do Axum
// e os dois-pontos que fazem parte do texto da própria rota.
fn pattern(path: &str) -> String {
    let mut result = String::with_capacity(path.len());
    for (i, segment) in path.split('/').enumerate() {
        if i > 0 {
            result.push('/');
        }
        if let Some(name) = segment.strip_prefix(':') {
            result.push('{');
            result.push_str(name);
            result.push('}');
        } else if segment.starts_with('*') {
            result.push('{');
            result.push_str(segment);
            result.push('}');
        } else {
            result.push_str(segment);
        }
    }
    result
}

macro_rules! methods {
    ($($method:ident),+) => {
        $(
            #[doc = concat!("Registra uma rota `", stringify!($method), "`, aceitando `/:id` e `/*resto`.")]
            pub fn $method<H, T>(mut self, path: &str, handler: H) -> Self
            where
                H: Handler<T, ()>,
                T: 'static,
            {
                self.router = self.router.route(&pattern(path), routing::$method(handler));
                self
            }
        )+
    };
}

impl App {
    pub fn new() -> Self {
        Self::default()
    }

    methods!(get, post, put, patch, delete, head, options);

    /// Agrupa rotas sob um prefixo. Para a raiz, use `merge`.
    pub fn mount(mut self, prefix: &str, router: Router) -> Self {
        self.router = self.router.nest(&pattern(prefix), router);
        self
    }

    /// Incorpora um roteador Axum, preservando os filtros locais dele.
    pub fn merge(mut self, router: Router) -> Self {
        self.router = self.router.merge(router);
        self
    }

    /// Define a resposta de rotas desconhecidas. O handler determina o status.
    pub fn fallback<H, T>(mut self, handler: H) -> Self
    where
        H: Handler<T, ()>,
        T: 'static,
    {
        self.router = self.router.fallback(handler);
        self
    }

    /// O primeiro filtro registrado recebe a requisição primeiro e a resposta por último.
    pub fn middleware<F, Fut>(mut self, filter: F) -> Self
    where
        F: Fn(Request, Next) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Response> + Send + 'static,
    {
        self.filters
            .push(Box::new(move |router| router.layer(from_fn(filter))));
        self
    }

    /// Retorne `Ok(request)` para continuar ou `Err(response)` para encerrar o fluxo.
    pub fn before<F, Fut>(self, filter: F) -> Self
    where
        F: Fn(Request) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Result<Request, Response>> + Send + 'static,
    {
        self.middleware(move |request, next| {
            let pending = filter(request);
            async move {
                match pending.await {
                    Ok(request) => next.run(request).await,
                    Err(response) => response,
                }
            }
        })
    }

    /// Modifica a resposta devolvida pelos filtros posteriores ou pelo handler.
    pub fn after<F, Fut>(self, filter: F) -> Self
    where
        F: Fn(Response) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Response> + Send + 'static,
    {
        self.middleware(move |request, next| {
            let filter = filter.clone();
            async move { filter(next.run(request).await).await }
        })
    }

    /// Limite do corpo em bytes. O padrão é 2 MiB.
    pub fn body_limit(mut self, bytes: usize) -> Self {
        self.body_limit = bytes;
        self
    }

    /// Prazo para produzir a resposta, sem incluir a transmissão do corpo.
    pub fn timeout(mut self, duration: Duration) -> Self {
        self.timeout = duration;
        self
    }

    /// Permite CORS com credenciais para uma origem HTTP(S) exata.
    /// Pode ser chamado várias vezes. Use a forma canônica, sem barra final.
    pub fn cors_origin(mut self, origin: &str) -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "origem CORS inválida");
        let url = Url::parse(origin).map_err(|_| invalid())?;
        if !matches!(url.scheme(), "http" | "https")
            || origin.contains('*')
            || origin != url.origin().ascii_serialization()
        {
            return Err(invalid());
        }
        self.origins
            .push(HeaderValue::from_str(origin).map_err(|_| invalid())?);
        Ok(self)
    }

    /// Monta as camadas padrão também sobre 404, 405 e respostas de erro.
    pub fn into_router(self) -> Router {
        let mut router = self.router;
        for layer in self.filters.into_iter().rev() {
            router = layer(router);
        }
        router = router
            .layer(DefaultBodyLimit::max(self.body_limit))
            .layer(RequestBodyLimitLayer::new(self.body_limit))
            .layer(TimeoutLayer::with_status_code(
                StatusCode::REQUEST_TIMEOUT,
                self.timeout,
            ))
            .layer(CatchPanicLayer::custom(|_| {
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }))
            .layer(
                CompressionLayer::new().compress_when(DefaultPredicate::new().and(public_content)),
            );
        if !self.origins.is_empty() {
            router = router.layer(
                CorsLayer::new()
                    .allow_origin(self.origins)
                    .allow_credentials(true)
                    .allow_methods([
                        Method::GET,
                        Method::HEAD,
                        Method::POST,
                        Method::PUT,
                        Method::PATCH,
                        Method::DELETE,
                        Method::OPTIONS,
                    ])
                    .allow_headers([
                        header::CONTENT_TYPE,
                        header::AUTHORIZATION,
                        HeaderName::from_static("x-tenant-id"),
                        HeaderName::from_static("x-csrf-token"),
                    ])
                    .expose_headers([
                        HeaderName::from_static("x-request-id"),
                        HeaderName::from_static("x-arara-cache"),
                        HeaderName::from_static("x-ratelimit-limit"),
                        HeaderName::from_static("x-ratelimit-remaining"),
                        HeaderName::from_static("x-ratelimit-reset"),
                        header::RETRY_AFTER,
                    ]),
            );
        }
        #[cfg(feature = "observability")]
        if let Some(obs) = self.observability {
            router = obs.layer(router);
        }
        #[cfg(feature = "audit")]
        if let Some(audit) = self.audit {
            router = audit.layer(router);
        }
        router.layer(from_fn(envelope))
    }

    /// Serve HTTP até o encerramento do processo. Para integrar TLS ou
    /// desligamento coordenado, use `into_router` com o servidor de sua escolha.
    pub async fn run(self, addr: &str) -> io::Result<()> {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        axum::serve(listener, self.into_router()).await
    }
}

// Evita comprimir cookies ou respostas marcadas como privadas pelo aplicativo.
fn public_content(_: StatusCode, _: Version, headers: &HeaderMap, _: &Extensions) -> bool {
    !headers.contains_key(header::SET_COOKIE)
        && headers.get_all(header::CACHE_CONTROL).iter().all(|value| {
            value.to_str().is_ok_and(|rules| {
                let rules = rules.to_ascii_lowercase();
                !rules.contains("private") && !rules.contains("no-store")
            })
        })
}

async fn envelope(mut request: Request, next: Next) -> Response {
    let start = Instant::now();
    let request_id = format!("{:032x}", rand::random::<u128>());
    let id = HeaderValue::from_str(&request_id).expect("hexadecimal é um cabeçalho válido");
    request.headers_mut().insert("x-request-id", id.clone());
    let method = match *request.method() {
        Method::GET
        | Method::HEAD
        | Method::POST
        | Method::PUT
        | Method::DELETE
        | Method::PATCH
        | Method::OPTIONS
        | Method::CONNECT
        | Method::TRACE => request.method().to_string(),
        _ => "OTHER".to_string(),
    };
    // Nunca registrar URI, valores de parâmetros, cabeçalhos ou corpo.
    let route = request.extensions().get::<MatchedPath>().cloned();
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert("x-request-id", id);
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        (
            "content-security-policy",
            "default-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'",
        ),
    ] {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
    tracing::info!(
        %request_id, %method, route = route.as_ref().map_or("<fallback>", MatchedPath::as_str),
        status = response.status().as_u16(), elapsed_ms = start.elapsed().as_millis() as u64,
        "http"
    );
    response
}

#[cfg(feature = "orm")]
impl App {
    /// Compartilha o pool do ORM com os handlers via `Extension<Database>`.
    pub fn orm(self, db: arara_orm::Database) -> Self {
        self.before(move |mut request| {
            let db = db.clone();
            async move {
                request.extensions_mut().insert(db);
                Ok(request)
            }
        })
    }
}
