use super::*;
use axum::{Router, response::Redirect, routing::get};
use std::time::Duration;
use tokio::{net::TcpListener, time::sleep};

fn fixed(config: &str) -> Result<Discovery> {
    Discovery::new(None, "test", Some(config), CircuitPolicy::default())
}

#[test]
fn malformed_configuration_is_rejected_without_secrets() {
    for input in [
        "",
        "web",
        "web=",
        "any url=http://127.0.0.1",
        "x=https://ok.test?token=secret",
        "x=https://user:secret@host",
        "x=https://host/path",
        "x=https://host/../",
        "x=https:host",
        "x=https:///host",
        "x=https://host/#pw",
        "x=http://169.254.169.254",
        "x=ftp://localhost",
        "x=http://localhost:0",
    ] {
        assert!(matches!(fixed(input), Err(Error::Configuration)));
    }
    let invalid = Discovery::new(
        Some("https://user:secret@localhost"),
        "test",
        None,
        CircuitPolicy::default(),
    );
    assert!(!format!("{:?}", invalid.err().unwrap()).contains("secret"));
}

#[tokio::test]
async fn rotation_deduplication_and_snapshot() {
    let d = fixed("users=https://a.test,users=https://b.test,users=https://b.test/").unwrap();
    assert_eq!(d.lookup("users").await.unwrap().len(), 2);
    assert_eq!(
        d.resolve("users").await.unwrap().as_str(),
        "https://a.test/"
    );
    assert_eq!(
        d.clone().resolve("users").await.unwrap().as_str(),
        "https://b.test/"
    );
    assert_eq!(
        d.resolve("users").await.unwrap().as_str(),
        "https://a.test/"
    );
    assert_eq!(d.resolve("missing").await, Err(Error::NotFound));
    assert_eq!(
        serde_json::to_value(d.snapshot().await.unwrap()).unwrap(),
        serde_json::json!([{"name":"users","instances":2,"state":"closed","failures":0}])
    );
    for path in [
        "https://other",
        "//other",
        "/\\host",
        "/x?a",
        "/#x",
        "/\nhost",
    ] {
        assert_eq!(d.get("users", path).await.err(), Some(Error::Path));
    }
}

async fn mock(policy: CircuitPolicy) -> (Discovery, tokio::task::JoinHandle<()>) {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = socket.local_addr().unwrap();
    let router = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/redirect", get(|| async { Redirect::temporary("/error") }))
        .route("/error", get(|| async { StatusCode::BAD_GATEWAY }))
        .route("/large", get(|| async { vec![0u8; BODY_LIMIT + 1] }))
        .route(
            "/slow",
            get(|| async { sleep(Duration::from_secs(2)).await }),
        );
    let server = tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
    let routes = format!("users=http://{host},others=http://{host}");
    (
        Discovery::new(None, "test", Some(&routes), policy).unwrap(),
        server,
    )
}

#[tokio::test]
async fn http_failures_and_recovery_are_per_service() {
    let (d, server) =
        mock(CircuitPolicy::new(1, Duration::from_millis(100), Duration::from_secs(1)).unwrap())
            .await;
    assert_eq!(
        d.get("users", "/missing").await.unwrap().status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        d.get("users", "/redirect").await.unwrap().status,
        StatusCode::TEMPORARY_REDIRECT
    );
    assert_eq!(d.get("users", "/large").await.err(), Some(Error::BodyLimit));
    assert_eq!(
        d.get("users", "/error").await.err(),
        Some(Error::Server(StatusCode::BAD_GATEWAY))
    );
    assert_eq!(
        d.clone().get("users", "/health").await.err(),
        Some(Error::Open)
    );
    assert_eq!(d.get("others", "/health").await.unwrap().body, b"ok");
    let status = d.snapshot().await.unwrap();
    assert_eq!((status[1].failures, status[1].state.as_str()), (1, "open"));
    sleep(Duration::from_millis(120)).await;
    assert_eq!(d.snapshot().await.unwrap()[1].state, "half_open");
    assert_eq!(d.get("users", "/health").await.unwrap().body, b"ok");
    assert_eq!(d.snapshot().await.unwrap()[1].state, "closed");
    server.abort();
}

#[tokio::test]
async fn http_deadline_opens_circuit() {
    let (d, server) =
        mock(CircuitPolicy::new(1, Duration::from_secs(10), Duration::from_millis(50)).unwrap())
            .await;
    assert_eq!(d.get("users", "/slow").await.err(), Some(Error::Timeout));
    assert_eq!(d.get("users", "/health").await.err(), Some(Error::Open));
    server.abort();
}

#[tokio::test]
async fn registry_failure_does_not_charge_the_service() {
    let stalled = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("redis://{}", stalled.local_addr().unwrap());
    let d = Discovery::new(
        Some(&url),
        "test",
        Some("api=https://api.test"),
        CircuitPolicy::default(),
    )
    .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(2), d.get("api", "/"))
        .await
        .unwrap();
    assert_eq!(result.err(), Some(Error::Registry));
    assert!(d.routes.lock().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "requer ARARA_REDIS_TEST_URL em um Redis descartável"]
async fn redis_live_discovery() {
    let url = env::var("ARARA_REDIS_TEST_URL").unwrap();
    let prefix = format!("discovery-test-{:032x}", rand::random::<u128>());
    let open = |prefix| Discovery::new(Some(&url), prefix, None, CircuitPolicy::default()).unwrap();
    let writer = open(&prefix);
    let reader = open(&prefix);
    let isolated = open(&format!("{prefix}-other"));
    let first = writer.register("api", "https://one.test", 1).await.unwrap();
    let other = writer.register("api", "https://one.test", 2).await.unwrap();
    let second = writer
        .register("api", "https://two.test", 1)
        .await
        .unwrap()
        .heartbeat();
    assert_eq!(reader.lookup("api").await.unwrap().len(), 2);
    assert!(isolated.lookup("api").await.unwrap().is_empty());
    other.remove().await.unwrap();
    assert_eq!(reader.lookup("api").await.unwrap().len(), 2);
    sleep(Duration::from_millis(650)).await;
    first.renew().await.unwrap();
    sleep(Duration::from_millis(600)).await;
    assert_eq!(reader.snapshot().await.unwrap()[0].instances, 2);
    sleep(Duration::from_millis(550)).await;
    assert_eq!(first.renew().await, Err(Error::Expired));
    assert_eq!(
        reader.resolve("api").await.unwrap().as_str(),
        "https://two.test/"
    );
    second.shutdown().await.unwrap();
    assert_eq!(reader.resolve("api").await, Err(Error::NotFound));
    assert!(reader.snapshot().await.unwrap().is_empty());
}
