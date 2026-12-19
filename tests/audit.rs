#![cfg(feature = "audit")]
use arara::{
    App, Inject,
    audit::{Audit, AuditRequest},
    axum::{
        body::Body,
        http::{Request, StatusCode},
    },
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tower::ServiceExt;

#[test]
fn invalid_configuration_fails_before_startup() {
    assert!(Audit::http(b"short").is_err());
    assert!(Audit::http(&[b' '; 32]).is_err());
    assert!(Audit::new(vec![], &[1; 32]).is_err());
}

#[tokio::test]
async fn http_logs_status_from_the_outer_layers_and_redacts_client_data() {
    let records = Arc::new(Mutex::new(Vec::new()));
    let capture = records.clone();
    let audit = Audit::http(&[5; 32]).unwrap().with_sink(move |record| {
        capture.lock().unwrap().push(record);
    });
    let app = App::new()
        .get("/accounts/:id", |ctx: Inject<AuditRequest>| async move {
            ctx.identify("acme", None, "issuer\0secret@example.com")
                .unwrap();
            assert!(ctx.identify("bravo", None, "second").is_err());
            "secret-response"
        })
        .get("/denied", async || StatusCode::FORBIDDEN)
        .get("/timeout", async || std::future::pending::<()>().await)
        .post("/large", async || StatusCode::OK)
        .body_limit(100)
        .timeout(Duration::from_millis(100));
    let api = audit.install(app).into_router();
    for (method, path, status) in [
        ("GET", "/accounts/secret-name?ticket=secret-query", 200),
        ("GET", "/accounts/other-name", 200),
        ("GET", "/denied", 403),
        ("GET", "/unmatched/secret-path", 404),
        ("secret-method", "/denied", 405),
        ("POST", "/large", 413),
        ("GET", "/timeout", 408),
    ] {
        let request = Request::builder()
            .uri(path)
            .method(method)
            .header("Authorization", "Bearer secret-token")
            .header("X-Request-ID", "secret-id")
            .header("X-Tenant-ID", "secret-tenant")
            .header("Cookie", "auth=secret-cookie")
            .header(
                "Content-Length",
                if path == "/large" { "200" } else { "11" },
            )
            .body(Body::from("secret-body"))
            .unwrap();
        let response = api.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), status);
        let records = records.lock().unwrap();
        let record = records.last().unwrap();
        assert_eq!(record.status, status);
        assert_eq!(record.request_id, response.headers()["x-request-id"]);
    }
    let records = records.lock().unwrap();
    assert_eq!(records.len(), 7);
    assert_eq!(records[0].route, "/accounts/{id}");
    assert_eq!(records[0].outcome, "success");
    assert_eq!(records[0].tenant_id.as_deref(), Some("acme"));
    assert_eq!(records[0].actor_id.as_ref().unwrap().len(), 64);
    assert_eq!(records[0].actor_id, records[1].actor_id);
    assert_ne!(records[0].request_id, records[1].request_id);
    assert_eq!(records[2].outcome, "denied");
    assert!(records[2].actor_id.is_none() && records[2].tenant_id.is_none());
    assert_eq!(records[3].route, "<fallback>");
    assert_eq!(records[4].method, "OTHER");
    assert!(!serde_json::to_string(&*records).unwrap().contains("secret"));
}
