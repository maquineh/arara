//! Servidor gRPC em um listener HTTP/2 independente, com TLS, mTLS, autenticação,
//! saúde padrão e suporte aos serviços gerados pelo Tonic. Veja `docs/grpc.md`.

use std::{
    convert::Infallible,
    env, fs,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use axum::{
    body::Body,
    http::{Request, header::AUTHORIZATION},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};
use tonic::{
    Status,
    server::NamedService,
    service::Routes,
    transport::{Certificate, Identity, Server, ServerTlsConfig, server::TcpIncoming},
};
use tower::Service;

pub use tonic;
pub use tonic_health;

mod observe;

/// Tipos de `proto/runtime.proto` gerados por `sh proto/generate.sh`.
pub mod v1 {
    include!("grpc/arara.v1.rs");
}

use v1::{
    GetInfoRequest, GetInfoResponse,
    runtime_server::{Runtime, RuntimeServer, SERVICE_NAME},
};

const HEALTH: &str = "grpc.health.v1.Health";
const CHECK: &str = "/grpc.health.v1.Health/Check";
const DRAIN: Duration = Duration::from_secs(3);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("nome da aplicação gRPC inválido")]
    Name,
    #[error("ARARA_GRPC_BIND exige endereço IP e porta")]
    Bind,
    #[error(
        "use um ARARA_GRPC_TOKEN aleatório de 32 a 256 caracteres ASCII alfanuméricos, '_' ou '-'"
    )]
    Token,
    #[error("endereço gRPC fora de loopback exige TLS")]
    TlsRequired,
    #[error(
        "verifique ARARA_GRPC_CERT, ARARA_GRPC_KEY e a CA de clientes opcional ARARA_GRPC_CLIENT_CA (PEM)"
    )]
    Tls,
    #[error("nome de serviço gRPC inválido ou já registrado")]
    Service,
    #[error("não foi possível iniciar a porta gRPC")]
    Listen(#[source] std::io::Error),
    #[error("falha no servidor gRPC")]
    Server,
    #[error("prazo de encerramento gRPC excedido")]
    Drain,
}

fn valid_token(token: &str) -> bool {
    (32..=256).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

/// Constrói a requisição com um token de serviço. Use TLS fora de loopback.
pub fn authorized<T>(message: T, token: &str) -> Result<tonic::Request<T>, Error> {
    if !valid_token(token) {
        return Err(Error::Token);
    }
    let mut request = tonic::Request::new(message);
    let mut auth = tonic::metadata::MetadataValue::try_from(format!("Bearer {token}"))
        .map_err(|_| Error::Token)?;
    auth.set_sensitive(true);
    request.metadata_mut().insert("authorization", auth);
    Ok(request)
}

fn valid_service(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && name.split('.').all(|part| {
            part.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

/// Construtor do servidor. O RPC `Runtime/GetInfo` e o serviço de saúde já vêm registrados.
#[must_use]
pub struct Grpc {
    name: String,
    bind: SocketAddr,
    digest: [u8; 32],
    identity: Option<Identity>,
    client_ca: Option<Certificate>,
    services: Vec<String>,
    routes: Routes,
}

impl Grpc {
    /// Sem `ARARA_GRPC_BIND` o servidor fica desativado.
    pub fn from_env(name: &str) -> Result<Option<Self>, Error> {
        let Some(addr) = env::var_os("ARARA_GRPC_BIND") else {
            return Ok(None);
        };
        let bind = addr
            .to_str()
            .ok_or(Error::Bind)?
            .parse()
            .map_err(|_| Error::Bind)?;
        let token = env::var("ARARA_GRPC_TOKEN").map_err(|_| Error::Token)?;
        let server = Self::new(name, bind, &token)?;
        match (
            env::var_os("ARARA_GRPC_CERT"),
            env::var_os("ARARA_GRPC_KEY"),
            env::var_os("ARARA_GRPC_CLIENT_CA"),
        ) {
            (None, None, None) => Ok(Some(server)),
            (Some(cert), Some(key), ca) => {
                let cert = fs::read(cert).map_err(|_| Error::Tls)?;
                let key = fs::read(key).map_err(|_| Error::Tls)?;
                Ok(Some(match ca {
                    None => server.tls(cert, key),
                    Some(ca) => server.mtls(cert, key, fs::read(ca).map_err(|_| Error::Tls)?),
                }))
            }
            _ => Err(Error::Tls),
        }
    }

    /// Gera uma credencial efêmera e reserva uma porta local aleatória em `start`.
    pub fn loopback(name: &str) -> Result<(Self, String), Error> {
        let token = format!(
            "{:032x}{:032x}",
            rand::random::<u128>(),
            rand::random::<u128>()
        );
        Ok((Self::new(name, ([127, 0, 0, 1], 0).into(), &token)?, token))
    }

    pub fn new(name: &str, bind: SocketAddr, token: &str) -> Result<Self, Error> {
        if !(1..=128).contains(&name.len())
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(Error::Name);
        }
        if !valid_token(token) {
            return Err(Error::Token);
        }
        Ok(Self {
            name: name.to_owned(),
            bind,
            digest: Sha256::digest(token.as_bytes()).into(),
            identity: None,
            client_ca: None,
            services: vec![HEALTH.to_owned(), SERVICE_NAME.to_owned()],
            routes: Routes::default(),
        })
    }

    /// Recebe o conteúdo PEM do certificado (incluindo a cadeia) e da chave.
    pub fn tls(mut self, cert: Vec<u8>, key: Vec<u8>) -> Self {
        self.identity = Some(Identity::from_pem(cert, key));
        self
    }

    /// Exige um certificado cliente válido para a CA fornecida em PEM.
    /// O handshake ocorre antes de qualquer RPC, inclusive Health/Check.
    /// O Bearer continua obrigatório para os métodos protegidos.
    pub fn mtls(self, cert: Vec<u8>, key: Vec<u8>, client_ca: Vec<u8>) -> Self {
        let mut server = self.tls(cert, key);
        server.client_ca = Some(Certificate::from_pem(client_ca));
        server
    }

    /// Adiciona um servidor gerado por `tonic-prost-build`, protegido pelo mesmo Bearer.
    pub fn service<S>(mut self, service: S) -> Result<Self, Error>
    where
        S: Service<Request<tonic::body::Body>, Error = Infallible>
            + NamedService
            + Clone
            + Send
            + Sync
            + 'static,
        S::Response: IntoResponse,
        S::Future: Send + 'static,
    {
        if !valid_service(S::NAME) || self.services.iter().any(|name| name == S::NAME) {
            return Err(Error::Service);
        }
        self.routes = self.routes.add_service(service);
        self.services.push(S::NAME.to_owned());
        Ok(self)
    }

    /// Aguarda o bind antes de retornar. Somente loopback pode usar HTTP/2 sem TLS.
    pub async fn start(self) -> Result<Running, Error> {
        let mut server = Server::builder()
            .max_concurrent_streams(128)
            .http2_max_header_list_size(16 * 1024)
            .timeout(Duration::from_secs(30));
        let mtls = self.client_ca.is_some();
        if let Some(identity) = self.identity {
            let mut tls = ServerTlsConfig::new()
                .identity(identity)
                .timeout(Duration::from_secs(5));
            if let Some(ca) = self.client_ca {
                tls = tls.client_ca_root(ca).client_auth_optional(false);
            }
            server = server.tls_config(tls).map_err(|_| Error::Tls)?;
        } else if !self.bind.ip().is_loopback() {
            return Err(Error::TlsRequired);
        }
        let listener = TcpListener::bind(self.bind).await.map_err(Error::Listen)?;
        let addr = listener.local_addr().map_err(Error::Listen)?;
        let incoming = TcpIncoming::from(listener).with_nodelay(Some(true));
        let (reporter, health) = tonic_health::server::health_reporter();
        for name in &self.services {
            reporter
                .set_service_status(name, tonic_health::ServingStatus::Serving)
                .await;
        }
        let metrics = GrpcMonitor(Arc::new(Counters {
            services: self.services,
            serving: AtomicBool::new(true),
            mtls,
            requests: AtomicU64::new(0),
            errors: AtomicU64::new(0),
        }));
        let runtime = RuntimeServer::new(Info {
            name: self.name,
            metrics: metrics.clone(),
            started: Instant::now(),
        })
        .max_decoding_message_size(4096);
        let guard = Guard {
            digest: self.digest,
            metrics: metrics.clone(),
        };
        let router = self
            .routes
            .add_service(health.max_decoding_message_size(4096))
            .add_service(runtime)
            .into_axum_router()
            .layer(from_fn(move |request, next| {
                guard.clone().check(request, next)
            }));
        let (tx, rx) = oneshot::channel();
        let worker = metrics.clone();
        let rpc = server.add_routes(Routes::from(router));
        let task = tokio::spawn(async move {
            let result = rpc
                .serve_with_incoming_shutdown(incoming, async {
                    let _ = rx.await;
                    worker.0.serving.store(false, Relaxed);
                    for service in
                        std::iter::once("").chain(worker.0.services.iter().map(String::as_str))
                    {
                        reporter
                            .set_service_status(service, tonic_health::ServingStatus::NotServing)
                            .await;
                    }
                })
                .await;
            worker.0.serving.store(false, Relaxed);
            result.map_err(|_| Error::Server)
        });
        Ok(Running {
            addr,
            metrics,
            stop: Some(tx),
            task,
        })
    }
}

struct Info {
    name: String,
    metrics: GrpcMonitor,
    started: Instant,
}

#[tonic::async_trait]
impl Runtime for Info {
    async fn get_info(
        &self,
        _: tonic::Request<GetInfoRequest>,
    ) -> Result<tonic::Response<GetInfoResponse>, Status> {
        Ok(tonic::Response::new(GetInfoResponse {
            name: self.name.clone(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            uptime_seconds: self.started.elapsed().as_secs(),
            services: self.metrics.0.services.clone(),
        }))
    }
}

struct Counters {
    services: Vec<String>,
    serving: AtomicBool,
    mtls: bool,
    requests: AtomicU64,
    errors: AtomicU64,
}

#[derive(Clone)]
pub struct GrpcMonitor(Arc<Counters>);

#[derive(Clone, Debug, Serialize)]
pub struct GrpcSnapshot {
    pub serving: bool,
    /// Indica que o listener gRPC exige certificados de cliente.
    pub mtls: bool,
    pub services: Vec<String>,
    pub requests: u64,
    pub errors: u64,
}

impl GrpcMonitor {
    /// Não inclui endereço, metadados, credenciais nem conteúdo dos RPCs.
    pub fn snapshot(&self) -> GrpcSnapshot {
        GrpcSnapshot {
            serving: self.0.serving.load(Relaxed),
            mtls: self.0.mtls,
            services: self.0.services.clone(),
            requests: self.0.requests.load(Relaxed),
            errors: self.0.errors.load(Relaxed),
        }
    }
}

#[derive(Clone)]
struct Guard {
    digest: [u8; 32],
    metrics: GrpcMonitor,
}

impl Guard {
    fn accepts(&self, req: &Request<Body>) -> bool {
        let mut values = req.headers().get_all(AUTHORIZATION).iter();
        let Some((scheme, value)) = values
            .next()
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split_once(' '))
        else {
            return false;
        };
        let token = value.trim_start_matches(' ');
        if !scheme.eq_ignore_ascii_case("bearer") || !valid_token(token) || values.next().is_some()
        {
            return false;
        }
        let actual: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        bool::from(self.digest.ct_eq(&actual))
    }

    async fn check(self, mut req: Request<Body>, next: Next) -> Response {
        self.metrics.0.requests.fetch_add(1, Relaxed);
        let response = if req.uri().path() != CHECK && !self.accepts(&req) {
            Status::unauthenticated("credencial de serviço inválida").into_http()
        } else {
            // O segredo de transporte não pertence aos metadados de negócio.
            req.headers_mut().remove(AUTHORIZATION);
            next.run(req).await
        };
        observe::track(response, self.metrics)
    }
}

/// Mantenha o handle enquanto o servidor estiver ativo.
#[must_use]
pub struct Running {
    addr: SocketAddr,
    metrics: GrpcMonitor,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<Result<(), Error>>,
}

impl Running {
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn monitor(&self) -> GrpcMonitor {
        self.metrics.clone()
    }

    pub fn snapshot(&self) -> GrpcSnapshot {
        self.metrics.snapshot()
    }

    /// Sinaliza o fim das operações e aguarda até três segundos para drenar chamadas.
    pub async fn shutdown(mut self) -> Result<(), Error> {
        self.stop.take();
        match tokio::time::timeout(DRAIN, &mut self.task).await {
            Ok(result) => result.map_err(|_| Error::Server)?,
            Err(_) => {
                self.task.abort();
                Err(Error::Drain)
            }
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.metrics.0.serving.store(false, Relaxed);
        self.stop.take();
    }
}
