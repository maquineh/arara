#![cfg(feature = "gateway")]

use arara::{
    App,
    circuit::CircuitPolicy,
    discovery::Discovery,
    gateway::{Error, Gateway},
    keycloak::Keycloak,
};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{any, get},
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tower::ServiceExt;

struct Server {
    url: String,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn start(router: Router) -> Server {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Server { url, handle }
}

fn discover(services: &str) -> Discovery {
    Discovery::new(None, "test", Some(services), CircuitPolicy::default()).unwrap()
}

fn rule() -> Value {
    json!({"prefix":"/gateway/itens","service":"catalogo","public":true,"methods":["GET","HEAD","POST","PUT","PATCH","DELETE"]})
}

fn proxy(services: &str, cfg: Value) -> Gateway {
    Gateway::from_json(None, discover(services), &json!([cfg]).to_string()).unwrap()
}

fn request(path: &str) -> Request {
    Request::get(path).body(Body::empty()).unwrap()
}

async fn dispatch(g: &Gateway, req: Request) -> Response {
    g.router().oneshot(req).await.unwrap()
}

async fn body(res: Response) -> String {
    String::from_utf8(to_bytes(res.into_body(), 1024 * 32).await.unwrap().to_vec()).unwrap()
}

#[test]
fn validates_routes_before_installing_handlers() {
    let services = discover("catalogo=http://127.0.0.1:3333");
    let parse = |cfg: Value| Gateway::from_json(None, services.clone(), &cfg.to_string()).err();
    for cfg in [json!([]), json!({}), json!([{}])] {
        assert_eq!(parse(cfg), Some(Error::Configuration));
    }
    for (name, value) in [
        ("service", json!("https://internal.example.org")),
        ("prefix", json!("/admin")),
        ("prefix", json!("/gateway/")),
        ("prefix", json!("/gateway/itens/")),
        ("prefix", json!("/gateway/{name}")),
        ("upstream_path", json!("/../privado")),
        ("upstream_path", json!("/gateway/outro")),
        ("upstream_path", json!("/Admin")),
        ("methods", json!(["GET", "GET"])),
        ("methods", json!([])),
        ("methods", json!(["TRACE"])),
        ("methods", json!(["CONNECT"])),
        ("public", json!(false)),
        ("forward_bearer", json!(true)),
        ("tenant", json!(true)),
        ("role", json!("admin")),
        ("extra", json!(true)),
    ] {
        let mut bad = rule();
        bad[name] = value;
        assert_eq!(parse(json!([bad])), Some(Error::Configuration), "{name}");
    }
    let mut protected = rule();
    protected["public"] = json!(false);
    protected["role"] = json!("itens:read");
    assert_eq!(parse(json!([protected])), Some(Error::MissingAuth));
    let mut nested = rule();
    nested["prefix"] = json!("/gateway/itens/novo");
    for pair in [
        json!([rule(), nested]),
        json!([nested, rule()]),
        json!([rule(), rule()]),
    ] {
        assert_eq!(parse(pair), Some(Error::Overlap));
    }
    let mut other = rule();
    other["prefix"] = json!("/gateway/itens-extra");
    assert!(parse(json!([other, rule()])).is_none());
}

#[tokio::test]
async fn endpoint_and_method_guards_run_before_connecting() {
    let gateway = proxy("catalogo=http://127.0.0.1:1", rule());
    for (path, expected) in [
        ("/gateway/itens2", 404),
        ("/gateway/itens//etc", 400),
        ("/gateway/itens/../privado", 400),
        ("/gateway/itens/%2e%2e/privado", 400),
        ("/gateway/itens/a%2fb", 400),
        ("/gateway/itens/a%252fb", 400),
        ("/gateway/itens/admin", 404),
        ("/gateway/itens/METRICS", 404),
        ("/gateway/itens/gateway/store", 404),
    ] {
        assert_eq!(
            dispatch(&gateway, request(path)).await.status(),
            expected,
            "{path}"
        );
    }
    let path = "/gateway/itens/1";
    let unsupported = Request::builder()
        .method("OPTIONS")
        .uri(path)
        .body(Body::empty())
        .unwrap();
    let res = dispatch(&gateway, unsupported).await;
    assert_eq!(res.status(), 405);
    assert_eq!(
        res.headers()[header::ALLOW],
        "GET, HEAD, POST, PUT, PATCH, DELETE"
    );
    for (name, value, expected) in [
        ("connection", "authorization", 400),
        ("upgrade", "websocket", 400),
        ("content-encoding", "gzip", 415),
    ] {
        let req = Request::get(path)
            .header(name, value)
            .body(Body::empty())
            .unwrap();
        assert_eq!(dispatch(&gateway, req).await.status(), expected);
    }
    let req = Request::get(path).body(Body::from("a")).unwrap();
    assert_eq!(dispatch(&gateway, req).await.status(), 400);
    let req = Request::post(path)
        .body(Body::from(vec![42u8; 2 * 1024 * 1024 + 1]))
        .unwrap();
    assert_eq!(dispatch(&gateway, req).await.status(), 413);
    let long = format!("{path}?q={}", "a".repeat(8192));
    assert_eq!(dispatch(&gateway, request(&long)).await.status(), 414);
    assert_eq!(gateway.snapshot()[0].errors, 0);
}

#[tokio::test]
async fn http_round_trip_preserves_payload_query_and_selected_headers_only() {
    async fn echo(req: Request) -> Response {
        let (parts, body) = req.into_parts();
        let headers = parts
            .headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_str().unwrap().to_owned()))
            .collect::<std::collections::HashMap<_, _>>();
        let payload = String::from_utf8(to_bytes(body, 1024).await.unwrap().to_vec()).unwrap();
        (StatusCode::CREATED,[
            ("set-cookie","session=private"),("access-control-allow-origin","*"),
            ("etag","private"),("connection","ETag"),("retry-after","10"),("x-user-id","trusted"),
        ], Json(json!({"path":parts.uri.to_string(),"method":parts.method.as_str(),"headers":headers,"payload":payload}))).into_response()
    }
    let backend = start(Router::new().fallback(echo)).await;
    let mut cfg = rule();
    cfg["upstream_path"] = json!("/api/produtos");
    let g = proxy(&format!("catalogo={}", backend.url), cfg);
    let front = start(App::new().merge(g.router()).into_router()).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for (method, suffix) in [
        ("GET", ""),
        ("POST", ""),
        ("PUT", "/2"),
        ("PATCH", "/3"),
        ("DELETE", "/4"),
    ] {
        let data = if method == "GET" {
            ""
        } else {
            r#"{"nome":"Café"}"#
        };
        let path = format!("{suffix}?ids=1&ids=2&q=caf%C3%A9%2B+%26x");
        let response = client
            .request(
                method.parse().unwrap(),
                format!("{}/gateway/itens{path}", front.url),
            )
            .header("host", "fake.test")
            .header("content-type", "application/json")
            .header("authorization", "Bearer secret")
            .header("connection", "Idempotency-Key, accept-language")
            .header("idempotency-key", "internal")
            .header("cookie", "secret")
            .header("accept-language", "pt")
            .header("x-user-id", "forged")
            .header("forwarded", "host=forged")
            .header("x-forwarded-host", "forged")
            .header("x-tenant-id", "forged")
            .header("traceparent", "forged")
            .header("if-match", r#""7""#)
            .body(data)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 201);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(response.headers()[header::RETRY_AFTER], "10");
        for name in [
            "set-cookie",
            "access-control-allow-origin",
            "x-user-id",
            "etag",
        ] {
            assert!(!response.headers().contains_key(name), "{name}");
        }
        let response: Value = response.json().await.unwrap();
        assert_eq!(response["method"], method);
        assert_eq!(response["path"], format!("/api/produtos{path}"));
        assert_eq!(response["payload"], data);
        let headers = &response["headers"];
        assert_eq!(headers["content-type"], "application/json");
        assert_eq!(headers["via"], "1.1 arara");
        assert_eq!(headers["if-match"], r#""7""#);
        assert_eq!(headers["host"], backend.url.trim_start_matches("http://"));
        for name in [
            "authorization",
            "cookie",
            "accept-language",
            "idempotency-key",
            "x-user-id",
            "x-tenant-id",
            "x-forwarded-host",
            "forwarded",
            "traceparent",
        ] {
            assert!(headers.get(name).is_none(), "{name}");
        }
    }
    let head = client
        .head(format!("{}/gateway/itens/1", front.url))
        .send()
        .await
        .unwrap();
    assert_eq!(head.status(), 201);
    assert!(head.bytes().await.unwrap().is_empty());
    assert_eq!(g.snapshot()[0].requests, 6);
}

#[tokio::test]
async fn same_discovery_round_robins_and_accounts_per_service() {
    let first = start(Router::new().route("/", get(async || "A"))).await;
    let second = start(Router::new().route("/", get(async || "B"))).await;
    let g = proxy(
        &format!("catalogo={},catalogo={}", first.url, second.url),
        rule(),
    );
    let mut replies = vec![];
    for path in ["/gateway/itens", "/gateway/itens/", "/gateway/itens"] {
        replies.push(body(dispatch(&g, request(path)).await).await);
    }
    assert_eq!(replies[0], replies[2]);
    assert_ne!(replies[0], replies[1]);
    assert!(replies.contains(&"A".to_owned()) && replies.contains(&"B".to_owned()));
    let unavailable = proxy("outro=http://127.0.0.1:1", rule());
    assert_eq!(
        dispatch(&unavailable, request("/gateway/itens"))
            .await
            .status(),
        503
    );
}

#[tokio::test]
async fn gateway_timeout_opens_the_shared_circuit_and_does_not_retry() {
    let hits = Arc::new(AtomicUsize::new(0));
    let count = hits.clone();
    let backend = start(Router::new().route(
        "/",
        any(move || async move {
            count.fetch_add(1, Ordering::Relaxed);
            std::future::pending::<String>().await
        }),
    ))
    .await;
    let policy = CircuitPolicy::new(1, Duration::from_secs(5), Duration::from_millis(200)).unwrap();
    let d = Discovery::new(
        None,
        "test",
        Some(&format!("catalogo={}", backend.url)),
        policy,
    )
    .unwrap();
    let g = Gateway::from_json(None, d.clone(), &json!([rule()]).to_string()).unwrap();
    let write = Request::post("/gateway/itens")
        .body(Body::from("once"))
        .unwrap();
    assert_eq!(dispatch(&g, write).await.status(), 504);
    assert_eq!(dispatch(&g, request("/gateway/itens")).await.status(), 503);
    assert_eq!(hits.load(Ordering::Relaxed), 1);
    assert_eq!(d.snapshot().await.unwrap()[0].state, "open");
    assert_eq!(g.snapshot()[0].errors, 2);
}

#[tokio::test]
async fn refuses_redirects_streams_and_large_responses_without_leaking_backend_data() {
    let backend = start(
        Router::new()
            .route(
                "/redirect",
                get(async || {
                    (
                        StatusCode::TEMPORARY_REDIRECT,
                        [(header::LOCATION, "/secret")],
                        "private",
                    )
                }),
            )
            .route("/secret", get(async || "secret"))
            .route(
                "/stream",
                get(async || {
                    (
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        "data: hidden",
                    )
                }),
            )
            .route("/full", get(async || vec![1u8; 2 * 1024 * 1024 + 1]))
            .route(
                "/fail",
                get(async || (StatusCode::INTERNAL_SERVER_ERROR, "stack trace")),
            )
            .route(
                "/invalid",
                get(async || (StatusCode::UNPROCESSABLE_ENTITY, "invalid")),
            ),
    )
    .await;
    for (path, expected) in [
        ("redirect", 502),
        ("stream", 502),
        ("full", 502),
        ("fail", 500),
        ("invalid", 422),
    ] {
        let g = proxy(&format!("catalogo={}", backend.url), rule());
        let res = dispatch(&g, request(&format!("/gateway/itens/{path}"))).await;
        assert_eq!(res.status(), expected, "{path}");
        assert!(!res.headers().contains_key(header::LOCATION));
        assert_eq!(
            body(res).await,
            if expected == 422 { "invalid" } else { "" }
        );
    }
}

#[tokio::test]
async fn protected_route_authenticates_before_body_or_discovery() {
    let auth = Keycloak::new("http://127.0.0.1:1/realms/test", "loja", "loja").unwrap();
    let services = discover("outro=http://127.0.0.1:1");
    let cfg = r#"[{"prefix":"/gateway/itens","service":"catalogo","methods":["POST"],"role":"itens:write"}]"#;
    let g = Gateway::from_json(Some(auth), services, cfg).unwrap();
    let request = Request::post("/gateway/itens")
        .body(Body::from(vec![0; 2 * 1024 * 1024 + 1]))
        .unwrap();
    let res = dispatch(&g, request).await;
    assert_eq!(res.status(), 401);
    assert_eq!(res.headers()[header::WWW_AUTHENTICATE], "Bearer");
    let stats = &g.snapshot()[0];
    assert_eq!(stats.denied, 1);
    assert!(stats.protected);
    let admin = serde_json::to_string(stats).unwrap();
    assert!(!admin.contains("itens:write") && !admin.contains("127.0.0.1"));
}

#[tokio::test]
async fn discovery_and_gateway_retry_only_safe_requests() {
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let server = start(Router::new().route(
        "/",
        any(move |req: Request| {
            let n = seen.fetch_add(1, Ordering::SeqCst);
            async move {
                if req.method() != axum::http::Method::GET || n.is_multiple_of(2) {
                    StatusCode::SERVICE_UNAVAILABLE
                } else {
                    StatusCode::OK
                }
            }
        }),
    ))
    .await;
    let d = discover(&format!("catalogo={}", server.url))
        .with_resilience(r#"{"catalogo":{"attempts":3,"max_concurrent":1,"backoff_ms":1}}"#)
        .unwrap();
    assert_eq!(d.get("catalogo", "/").await.unwrap().status, 200);
    assert_eq!(count.load(Ordering::SeqCst), 2);
    let g = Gateway::from_json(None, d.clone(), &json!([rule()]).to_string()).unwrap();
    let path = "/gateway/itens";
    assert_eq!(dispatch(&g, request(path)).await.status(), 200);
    assert_eq!(count.load(Ordering::SeqCst), 4);
    assert_eq!(
        dispatch(&g, Request::post(path).body(Body::from("x")).unwrap())
            .await
            .status(),
        503
    );
    assert_eq!(count.load(Ordering::SeqCst), 5);
    let result = d
        .resilience("catalogo")
        .unwrap()
        .once(|| async { Ok::<_, ()>(dispatch(&g, request(path)).await.status()) })
        .await;
    assert_eq!(result, Ok(StatusCode::SERVICE_UNAVAILABLE));
    assert_eq!(count.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn timeout_releases_bulkhead_and_invalid_configuration_fails() {
    let server = start(Router::new().route(
        "/",
        get(|| async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            "ok"
        }),
    ))
    .await;
    let base = discover(&format!("catalogo={}", server.url));
    for json in [
        r#"{"catalogo":{"attempts":15}}"#,
        r#"{"catalogo":{"typo":10}}"#,
        r#"{"x y":{}}"#,
    ] {
        assert!(base.clone().with_resilience(json).is_err());
    }
    let d = base
        .with_resilience(r#"{"catalogo":{"timeout_ms":30,"total_ms":55,"max_concurrent":1}}"#)
        .unwrap();
    let g = Gateway::from_json(None, d.clone(), &json!([rule()]).to_string()).unwrap();
    assert_eq!(dispatch(&g, request("/gateway/itens")).await.status(), 504);
    assert_eq!(d.resilience("catalogo").unwrap().available(), 1);
}

#[tokio::test]
async fn disabled_flags_do_not_proxy_or_accept_spoofed_attributes() {
    let server = start(Router::new().route("/", get(|| async { "ok" }))).await;
    let d = discover(&format!("catalogo={}", server.url));
    let mut cfg = rule();
    cfg["flag"] = json!("beta");
    let g = Gateway::from_json(None, d, &json!([cfg]).to_string()).unwrap();
    let call = || {
        Request::get("/gateway/itens")
            .header("x-tenant-id", "acme")
            .body(Body::empty())
            .unwrap()
    };
    assert_eq!(dispatch(&g, call()).await.status(), 404);
    g.flags()
        .replace(r#"{"beta":{"enabled":true,"tenants":["acme"]}}"#)
        .unwrap();
    assert_eq!(dispatch(&g, call()).await.status(), 404);
    g.flags().replace(r#"{"beta":true}"#).unwrap();
    assert_eq!(dispatch(&g, call()).await.status(), 200);
}
