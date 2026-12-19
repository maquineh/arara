use std::{
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

use arara::App;
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Path, Request},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use tower::ServiceExt;

fn request(path: &str) -> Request {
    Request::builder().uri(path).body(Body::empty()).unwrap()
}

async fn text(response: Response) -> String {
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    String::from_utf8(body.into()).unwrap()
}

#[tokio::test]
async fn params_splat_mount_merge_and_fallback() {
    let api = Router::new().route("/versao", get(|| async { "v1" }));
    let health = Router::new().route("/saude", get(|| async { "OK" }));
    let router = App::new()
        .get("/ola/:nome", |Path(name): Path<String>| async move {
            format!("Olá, {name}")
        })
        .get("/arquivos/*resto", |Path(path): Path<String>| async move {
            path
        })
        .get("/nativo/{id}", |Path(id): Path<String>| async move { id })
        .mount("/api", api)
        .merge(health)
        .fallback(|| async { (StatusCode::NOT_FOUND, "ausente") })
        .into_router();
    for (path, expected) in [
        ("/ola/Jo%C3%A3o", "Olá, João"),
        ("/arquivos/pasta/dados.csv", "pasta/dados.csv"),
        ("/nativo/123", "123"),
        ("/api/versao", "v1"),
        ("/saude", "OK"),
    ] {
        let response = router.clone().oneshot(request(path)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(text(response).await, expected);
    }
    let missing = router.oneshot(request("/outra")).await.unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(text(missing).await, "ausente");
}

#[tokio::test]
async fn verbs_and_method_not_allowed() {
    let router = App::new()
        .post("/", || async { "post" })
        .put("/", || async { "put" })
        .patch("/", || async { "patch" })
        .delete("/", || async { "delete" })
        .options("/", || async { "options" })
        .head("/", || async { StatusCode::NO_CONTENT })
        .into_router();
    for method in [
        Method::POST,
        Method::PUT,
        Method::PATCH,
        Method::DELETE,
        Method::OPTIONS,
    ] {
        let mut req = request("/");
        *req.method_mut() = method.clone();
        let res = router.clone().oneshot(req).await.unwrap();
        assert_eq!(text(res).await, method.as_str().to_lowercase());
    }
    let mut head = request("/");
    *head.method_mut() = Method::HEAD;
    assert_eq!(
        router.clone().oneshot(head).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        router.oneshot(request("/")).await.unwrap().status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
}

#[tokio::test]
async fn global_filters_wrap_in_order_and_before_can_halt() {
    let router = App::new()
        .get("/antes", |headers: HeaderMap| async move {
            headers["x-test"].to_str().unwrap().to_owned()
        })
        .middleware(|req, next| async move {
            let mut res = next.run(req).await;
            assert_eq!(res.headers()["x-after"], "1");
            res.headers_mut().insert("x-outer", "2".parse().unwrap());
            res
        })
        .after(|mut res| async move {
            res.headers_mut().insert("x-after", "1".parse().unwrap());
            res
        })
        .before(|mut req| async move {
            if req.uri().path() == "/depois" {
                return Err(StatusCode::FORBIDDEN.into_response());
            }
            req.headers_mut().insert("x-test", "feito".parse().unwrap());
            Ok(req)
        })
        .get("/depois", || async { "não deve executar" })
        .into_router();
    let ok = router.clone().oneshot(request("/antes")).await.unwrap();
    assert_eq!(ok.headers()["x-outer"], "2");
    assert_eq!(text(ok).await, "feito");
    let denied = router.oneshot(request("/depois")).await.unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert_eq!(denied.headers()["x-outer"], "2");
}

#[tokio::test]
async fn limit_with_or_without_content_length() {
    let router = App::new()
        .body_limit(4)
        .post("/", |body: String| async move { body })
        .into_router();
    for (value, declared, expected) in [
        ("1234", None, StatusCode::OK),
        ("12345", None, StatusCode::PAYLOAD_TOO_LARGE),
        ("12345", Some(5), StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        let mut req = Request::builder().method(Method::POST).uri("/");
        if let Some(length) = declared {
            req = req.header(header::CONTENT_LENGTH, length);
        }
        let res = router
            .clone()
            .oneshot(req.body(Body::from(value)).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), expected);
        assert_eq!(res.headers()["x-content-type-options"], "nosniff");
    }
}

#[tokio::test]
async fn error_envelope_timeout_and_panic() {
    async fn broken() -> &'static str {
        panic!("detalhe interno");
    }
    let router = App::new()
        .timeout(Duration::from_millis(10))
        .get("/lenta", || async { std::future::pending::<()>().await })
        .get("/falha", broken)
        .into_router();
    for (path, status) in [
        ("/falha", StatusCode::INTERNAL_SERVER_ERROR),
        ("/lenta", StatusCode::REQUEST_TIMEOUT),
        ("/desconhecido", StatusCode::NOT_FOUND),
    ] {
        let res = router.clone().oneshot(request(path)).await.unwrap();
        assert_eq!(res.status(), status);
        assert!(res.headers().contains_key("x-request-id"));
        assert_eq!(res.headers()["referrer-policy"], "no-referrer");
        assert_eq!(res.headers()["x-frame-options"], "DENY");
        assert!(res.headers().contains_key("content-security-policy"));
        assert!(!text(res).await.contains("detalhe interno"));
    }
}

#[tokio::test]
async fn gzip_skips_private_responses() {
    let router = App::new()
        .get("/publica", || async { "x".repeat(200) })
        .get("/privada", || async {
            (
                [(header::CACHE_CONTROL, "private, no-store")],
                "x".repeat(200),
            )
        })
        .get("/cookie", || async {
            ([(header::SET_COOKIE, "teste=1")], "x".repeat(200))
        })
        .into_router();
    for path in ["/publica", "/privada", "/cookie"] {
        let mut req = request(path);
        req.headers_mut()
            .insert(header::ACCEPT_ENCODING, "gzip".parse().unwrap());
        let res = router.clone().oneshot(req).await.unwrap();
        if path == "/publica" {
            assert_eq!(res.headers()[header::CONTENT_ENCODING], "gzip");
        } else {
            assert!(!res.headers().contains_key(header::CONTENT_ENCODING));
        }
    }
}

#[tokio::test]
async fn cors_requires_an_explicit_exact_origin() {
    for invalid in [
        "*",
        "null",
        "file:///var/tmp",
        "https://*.site.test",
        "https://ui.test/path",
        "https://user@ui.test",
    ] {
        assert!(App::new().cors_origin(invalid).is_err());
    }
    let preflight = |origin: &str| {
        Request::builder()
            .method(Method::OPTIONS)
            .uri("/")
            .header(header::ORIGIN, origin)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .body(Body::empty())
            .unwrap()
    };
    let origin = "https://ui.test";
    let app = || App::new().post("/", || async { "ok" });
    let closed = app()
        .into_router()
        .oneshot(preflight(origin))
        .await
        .unwrap();
    assert!(
        !closed
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
    );
    let router = app().cors_origin(origin).unwrap().into_router();
    let allowed = router.clone().oneshot(preflight(origin)).await.unwrap();
    assert_eq!(
        allowed.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        origin
    );
    assert_eq!(
        allowed.headers()[header::ACCESS_CONTROL_ALLOW_CREDENTIALS],
        "true"
    );
    let denied = router
        .oneshot(preflight("https://ui.test.evil"))
        .await
        .unwrap();
    assert!(
        !denied
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
    );
}

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl io::Write for Logs {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn request_id_is_regenerated_and_logs_only_use_route_templates() {
    let logs = Logs::default();
    let sink = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || sink.clone())
        .with_ansi(false)
        .finish();
    // Este binário de integração usa um único subscriber inclusive em testes paralelos.
    tracing::subscriber::set_global_default(subscriber).unwrap();
    let router = App::new()
        .get("/item/:id", |headers: HeaderMap| async move {
            headers["x-request-id"].to_str().unwrap().to_owned()
        })
        .into_router();
    let mut ids = Vec::new();
    for _ in 0..2 {
        let mut req = request("/item/segredo?code=senha");
        req.headers_mut()
            .insert("x-request-id", "forjado".parse().unwrap());
        let res = router.clone().oneshot(req).await.unwrap();
        let id = res.headers()["x-request-id"].to_str().unwrap().to_owned();
        assert_ne!(id, "forjado");
        assert_eq!(text(res).await, id);
        ids.push(id);
    }
    assert_ne!(ids[0], ids[1]);
    let log = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("/item/{id}"));
    assert!(log.contains(&ids[0]));
    for sensitive in ["segredo", "senha", "forjado"] {
        assert!(!log.contains(sensitive));
    }
}
