#![cfg(feature = "grpc")]

use arara::grpc::{
    Error, Grpc, authorized,
    tonic::{self, Code, Request, Response, Status, codegen::tokio_stream, transport::Channel},
    tonic_health::pb::{
        HealthCheckRequest, health_check_response::ServingStatus, health_client::HealthClient,
    },
    v1::{GetInfoRequest, runtime_client::RuntimeClient},
};

mod loja {
    include!("grpc/loja.v1.rs");
}

use loja::{
    Consulta, Filtro, Produto,
    catalogo_client::CatalogoClient,
    catalogo_server::{Catalogo, CatalogoServer},
};

struct Estoque;

fn product(id: u64) -> Produto {
    Produto {
        id,
        nome: format!("Item {id}"),
        centavos: 100 * id,
    }
}

#[tonic::async_trait]
impl Catalogo for Estoque {
    async fn consultar(&self, request: Request<Consulta>) -> Result<Response<Produto>, Status> {
        assert!(request.metadata().get("authorization").is_none());
        let id = request.into_inner().id;
        if id == 0 {
            return Err(Status::not_found("produto ausente"));
        }
        Ok(Response::new(product(id)))
    }

    type ListarStream = tokio_stream::Iter<std::vec::IntoIter<Result<Produto, Status>>>;

    async fn listar(
        &self,
        request: Request<Filtro>,
    ) -> Result<Response<Self::ListarStream>, Status> {
        let minimum = request.into_inner().minimo_centavos;
        let mut items: Vec<_> = (1..=3)
            .map(product)
            .filter(|p| p.centavos >= minimum)
            .map(Ok)
            .collect();
        if minimum == 0 {
            items.push(Err(Status::unavailable("estoque indisponível")));
        }
        Ok(Response::new(tokio_stream::iter(items)))
    }
}

#[tokio::test]
async fn health_and_authorized_runtime_over_http2() {
    let (builder, token) = Grpc::loopback("loja").unwrap();
    let server = builder.start().await.unwrap();
    let monitor = server.monitor();
    assert!(monitor.snapshot().serving);
    let address = server.local_addr();
    let url = format!("http://{address}");
    let channel = Channel::from_shared(url).unwrap().connect().await.unwrap();
    let mut health = HealthClient::new(channel.clone());
    for name in ["", "arara.v1.Runtime"] {
        let reply = health
            .check(HealthCheckRequest {
                service: name.into(),
            })
            .await
            .unwrap();
        assert_eq!(reply.into_inner().status(), ServingStatus::Serving);
    }
    let unknown = health
        .check(HealthCheckRequest {
            service: "unknown".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(unknown.code(), Code::NotFound);
    let mut client = RuntimeClient::new(channel);
    let info = client
        .get_info(authorized(GetInfoRequest {}, &token).unwrap())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(info.name, "loja");
    assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(info.services, monitor.snapshot().services);
    assert_eq!(monitor.snapshot().requests, 4);
    assert_eq!(monitor.snapshot().errors, 1);
    let public = serde_json::to_string(&monitor.snapshot()).unwrap();
    assert!(!public.contains(&token));
    assert!(!public.contains("127.0.0.1"));
    server.shutdown().await.unwrap();
    assert!(!monitor.snapshot().serving);
    assert!(tokio::net::TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn missing_invalid_and_repeated_metadata_are_rejected() {
    let (builder, token) = Grpc::loopback("loja").unwrap();
    let server = builder.start().await.unwrap();
    let mut client = RuntimeClient::connect(format!("http://{}", server.local_addr()))
        .await
        .unwrap();
    let mut repeated = authorized(GetInfoRequest {}, &token).unwrap();
    repeated
        .metadata_mut()
        .append("authorization", format!("Bearer {token}").parse().unwrap());
    for request in [
        Request::new(GetInfoRequest {}),
        authorized(GetInfoRequest {}, &"a".repeat(64)).unwrap(),
        repeated,
    ] {
        let err = client.get_info(request).await.unwrap_err();
        assert_eq!(err.code(), Code::Unauthenticated);
        assert!(!err.to_string().contains(&token));
    }
    assert_eq!(server.snapshot().errors, 3);
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn custom_services_share_authorization_health_and_stream_metrics() {
    let (builder, token) = Grpc::loopback("loja").unwrap();
    let server = builder
        .service(CatalogoServer::new(Estoque))
        .unwrap()
        .start()
        .await
        .unwrap();
    let url = format!("http://{}", server.local_addr());
    let channel = Channel::from_shared(url).unwrap().connect().await.unwrap();
    let mut health = HealthClient::new(channel.clone());
    assert_eq!(
        health
            .check(HealthCheckRequest {
                service: "loja.v1.Catalogo".into()
            })
            .await
            .unwrap()
            .into_inner()
            .status(),
        ServingStatus::Serving
    );
    let mut client = CatalogoClient::new(channel);
    assert_eq!(
        client
            .consultar(Consulta { id: 7 })
            .await
            .unwrap_err()
            .code(),
        Code::Unauthenticated
    );
    let req = |id| authorized(Consulta { id }, &token).unwrap();
    assert_eq!(
        client.consultar(req(7)).await.unwrap().into_inner(),
        product(7)
    );
    assert_eq!(
        client.consultar(req(0)).await.unwrap_err().code(),
        Code::NotFound
    );
    let filter = |minimo_centavos| authorized(Filtro { minimo_centavos }, &token).unwrap();
    let mut stream = client.listar(filter(200)).await.unwrap().into_inner();
    assert_eq!(stream.message().await.unwrap(), Some(product(2)));
    assert_eq!(stream.message().await.unwrap(), Some(product(3)));
    assert!(stream.message().await.unwrap().is_none());
    let mut stream = client.listar(filter(0)).await.unwrap().into_inner();
    for i in 1..=3 {
        assert_eq!(stream.message().await.unwrap(), Some(product(i)));
    }
    assert_eq!(
        stream.message().await.unwrap_err().code(),
        Code::Unavailable
    );
    assert_eq!(server.snapshot().requests, 6);
    assert_eq!(server.snapshot().errors, 3);
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn rejects_weak_credentials_duplicate_services_and_invalid_tls() {
    let bind = ([127, 0, 0, 1], 0).into();
    for bad in ["", "fraco", &"a".repeat(257), &" ".repeat(48)] {
        assert!(matches!(Grpc::new("loja", bind, bad), Err(Error::Token)));
        assert!(matches!(authorized((), bad), Err(Error::Token)));
    }
    assert!(matches!(Grpc::loopback("a/b"), Err(Error::Name)));
    let (builder, token) = Grpc::loopback("loja").unwrap();
    let app = builder.service(CatalogoServer::new(Estoque)).unwrap();
    assert!(matches!(
        app.service(CatalogoServer::new(Estoque)),
        Err(Error::Service)
    ));
    let external = Grpc::new("loja", ([0, 0, 0, 0], 0).into(), &token).unwrap();
    assert!(matches!(external.start().await, Err(Error::TlsRequired)));
    let broken = Grpc::new("loja", bind, &token).unwrap().tls(vec![], vec![]);
    assert!(matches!(broken.start().await, Err(Error::Tls)));
}

#[tokio::test]
async fn watch_requires_token_and_notifies_clients_before_drain() {
    let (builder, token) = Grpc::loopback("loja").unwrap();
    let server = builder.start().await.unwrap();
    let duplicate = Grpc::new("outro", server.local_addr(), &token).unwrap();
    assert!(matches!(duplicate.start().await, Err(Error::Listen(_))));
    let url = format!("http://{}", server.local_addr());
    let channel = Channel::from_shared(url).unwrap().connect().await.unwrap();
    let mut health = HealthClient::new(channel);
    let check = HealthCheckRequest {
        service: "arara.v1.Runtime".into(),
    };
    assert_eq!(
        health.watch(check.clone()).await.unwrap_err().code(),
        Code::Unauthenticated
    );
    let mut watch = health
        .watch(authorized(check, &token).unwrap())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        watch.message().await.unwrap().unwrap().status(),
        ServingStatus::Serving
    );
    let done = tokio::spawn(server.shutdown());
    let next = tokio::time::timeout(std::time::Duration::from_secs(2), watch.message())
        .await
        .unwrap();
    assert_eq!(next.unwrap().unwrap().status(), ServingStatus::NotServing);
    drop(watch);
    done.await.unwrap().unwrap();
}
