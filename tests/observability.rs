#![cfg(feature = "observability")]

use std::{future::pending, sync::Arc, time::Duration};

use arara::{
    App,
    observability::{Error, Observability, inject_context},
};
use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::Request,
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use tokio::sync::{Notify, mpsc};
use tower::ServiceExt;

const TOKEN: &str = "a7_long_test_credential_here";

async fn panic_handler() {
    panic!("test")
}

fn request(path: &str) -> Request {
    Request::builder().uri(path).body(Body::empty()).unwrap()
}

async fn text(response: Response) -> String {
    String::from_utf8(
        to_bytes(response.into_body(), 128 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap()
}

#[test]
fn rejects_weak_tokens_bad_services_and_insecure_otlp() {
    assert!(matches!(
        Observability::new("svc", Some("weak"), None),
        Err(Error::Token)
    ));
    assert!(matches!(
        Observability::new("unsafe\"", None, None),
        Err(Error::Service)
    ));
    for target in [
        "http://external.test/v1/traces",
        "http://user:password@localhost",
        "https://external.test/?auth=secret",
        "file:///tmp/traces",
    ] {
        assert!(matches!(
            Observability::new("svc", None, Some(target)),
            Err(Error::Endpoint)
        ));
    }
}

#[tokio::test]
async fn disabled_scraping_keeps_local_stats_and_measures_framework_errors() {
    let obs = Observability::new("svc", None, None).unwrap();
    let app = App::new()
        .timeout(Duration::from_millis(10))
        .get("/slow", pending::<String>)
        .get("/panic", panic_handler);
    let router = obs.instrument(app).into_router();
    for (path, status) in [("/metrics", 404), ("/slow", 408), ("/panic", 500)] {
        let response = router.clone().oneshot(request(path)).await.unwrap();
        assert_eq!(response.status(), status);
    }
    let stats = obs.snapshot();
    assert_eq!((stats.requests, stats.errors, stats.in_flight), (3, 1, 0));
    assert_eq!(stats.history.iter().sum::<u64>(), 3);
    obs.shutdown().await.unwrap();
}

#[tokio::test]
async fn protected_scrape_uses_templates_and_skips_admin_polling() {
    let obs = Observability::new("svc", Some(TOKEN), None).unwrap();
    let router = obs
        .instrument(
            App::new()
                .get("/admin/stats", || async { "ok" })
                .get("/items/:id", || async { StatusCode::BAD_GATEWAY }),
        )
        .into_router();
    for path in [
        "/admin/stats",
        "/items/private-id?secret=hidden",
        "/unknown-id",
    ] {
        router.clone().oneshot(request(path)).await.unwrap();
    }
    let custom = Request::builder()
        .method("UNTRUSTED")
        .uri("/items/private-id")
        .body(Body::empty())
        .unwrap();
    router.clone().oneshot(custom).await.unwrap();
    let auth = format!("bearer  {TOKEN}");
    for values in [
        vec![],
        vec!["Bearer wrong"],
        vec![auth.as_str(), auth.as_str()],
    ] {
        let mut req = request("/metrics");
        for value in values {
            req.headers_mut()
                .append(header::AUTHORIZATION, value.parse().unwrap());
        }
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), 401);
        assert_eq!(resp.headers()[header::WWW_AUTHENTICATE], "Bearer");
    }
    let mut req = request("/metrics");
    req.headers_mut()
        .insert(header::AUTHORIZATION, auth.parse().unwrap());
    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
    let body = text(resp).await;
    for hidden in [
        TOKEN,
        "/admin",
        "/metrics",
        "private-id",
        "hidden",
        "unknown-id",
        "UNTRUSTED",
    ] {
        assert!(!body.contains(hidden));
    }
    assert!(body.contains(
        "arara_http_errors_total{service=\"svc\",method=\"GET\",route=\"/items/{id}\"} 1"
    ));
    assert!(body.contains("route=\"<fallback>\""));
    assert!(body.contains("method=\"_OTHER\""));
    assert_eq!(obs.snapshot().requests, 3);
}

#[tokio::test]
async fn aborted_request_releases_in_flight_gauge() {
    let obs = Observability::new("svc", None, None).unwrap();
    let started = Arc::new(Notify::new());
    let waiter = started.clone();
    let app = App::new().get("/", move || async move {
        started.notify_one();
        pending::<String>().await
    });
    let task = tokio::spawn(obs.instrument(app).into_router().oneshot(request("/")));
    waiter.notified().await;
    assert_eq!(obs.snapshot().in_flight, 1);
    task.abort();
    let _ = task.await;
    assert_eq!(obs.snapshot().in_flight, 0);
}

#[tokio::test]
async fn exports_otlp_protobuf_with_remote_parent_and_propagates_context() {
    let (tx, mut rx) = mpsc::channel(1);
    let mock = Router::new().route(
        "/v1/traces",
        axum::routing::post(move |headers: HeaderMap, data: Bytes| async move {
            tx.send((headers, data)).await.unwrap();
            StatusCode::OK
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = format!("http://{}/v1/traces", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let obs = Observability::new("arara-demo", None, Some(&target)).unwrap();
    let app = App::new().get("/items/:id", || async {
        tokio::task::yield_now().await;
        let mut headers = HeaderMap::new();
        inject_context(&mut headers);
        headers["traceparent"].to_str().unwrap().to_owned()
    });
    let parent = "00-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-bbbbbbbbbbbbbbbb-01";
    let req = Request::builder()
        .uri("/items/private-id?pin=hidden")
        .header("traceparent", parent)
        .header("tracestate", "test=private-state")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap();
    let child = text(
        obs.instrument(app)
            .into_router()
            .oneshot(req)
            .await
            .unwrap(),
    )
    .await;
    assert!(child.starts_with("00-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-"));
    assert_ne!(child, parent);
    obs.shutdown().await.unwrap();
    let (headers, data) = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(headers[header::CONTENT_TYPE], "application/x-protobuf");
    assert!(data.windows(16).any(|bytes| bytes == [0xaa; 16]));
    assert!(data.windows(8).any(|bytes| bytes == [0xbb; 8]));
    let payload = String::from_utf8_lossy(&data);
    for expected in ["arara-demo", "GET /items/{id}", "http.response.status_code"] {
        assert!(payload.contains(expected));
    }
    for hidden in ["private-id", "private-state", "hidden", TOKEN] {
        assert!(!payload.contains(hidden));
    }
    server.abort();
}

#[cfg(feature = "discovery")]
#[tokio::test]
async fn discovery_forwards_only_the_trace_parent_to_the_next_service() {
    use arara::discovery::Discovery;
    let downstream = Router::new()
        .route(
            "/inspect",
            axum::routing::get(async |headers: HeaderMap| {
                assert!(!headers.contains_key("tracestate"));
                assert!(!headers.contains_key("baggage"));
                assert!(!headers.contains_key("authorization"));
                headers["traceparent"].to_str().unwrap().to_string()
            }),
        )
        .route("/v1/traces", axum::routing::post(async || StatusCode::OK));
    let addr = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", addr.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(addr, downstream).await.unwrap() });
    let obs = Observability::new("frontend", None, Some(&format!("{url}/v1/traces"))).unwrap();
    let d = Discovery::new(
        None,
        "demo",
        Some(&format!("downstream={url}")),
        Default::default(),
    )
    .unwrap();
    let app = App::new().get("/", move || async move {
        d.get("downstream", "/inspect").await.unwrap().body
    });
    let parent = "00-11111111111111111111111111111111-2222222222222222-01";
    let req = Request::builder()
        .uri("/")
        .header("traceparent", parent)
        .header("tracestate", "tenant=private")
        .header("baggage", "secret=private")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap();
    let child = text(
        obs.instrument(app)
            .into_router()
            .oneshot(req)
            .await
            .unwrap(),
    )
    .await;
    assert!(child.starts_with("00-11111111111111111111111111111111-"));
    assert_ne!(child, parent);
    obs.shutdown().await.unwrap();
    server.abort();
}
