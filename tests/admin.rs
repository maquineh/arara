#![cfg(feature = "admin")]

use arara::{
    App, Router,
    admin::Admin,
    axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode, header},
        response::Response,
    },
    cron::Scheduler,
    discovery::Discovery,
    observability::Observability,
};
use tower::ServiceExt;

const SECRET: &str = "testTokenForAdminIntegrationOnly0001";
const API: &str = "/admin/api/overview";

fn fixture() -> (Scheduler, Router) {
    let jobs = Scheduler::new();
    jobs.add("teste", "0 0 * * *", || async { Ok(()) }).unwrap();
    let obs = Observability::new("api", None, None).unwrap();
    let d = Discovery::new(
        None,
        "demo",
        Some("api=https://internal.example.org"),
        Default::default(),
    )
    .unwrap();
    let admin = Admin::with_token("api", SECRET, obs.clone())
        .unwrap()
        .discovery(d)
        .scheduler(jobs.clone());
    (
        jobs,
        obs.instrument(
            App::new()
                .get("/itens/:id", async || "ok")
                .merge(admin.router()),
        )
        .into_router(),
    )
}

async fn call(router: &Router, method: &str, path: &str, tokens: &[&str]) -> Response {
    let mut req = Request::builder().method(method).uri(path);
    for token in tokens {
        req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    router
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn public_shell_has_no_credentials_or_access_to_data() {
    let (jobs, app) = fixture();
    let html = call(&app, "GET", "/admin", &[]).await;
    assert_eq!(html.status(), StatusCode::OK);
    assert!(
        html.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
    let text = to_bytes(html.into_body(), 65536).await.unwrap();
    assert!(!std::str::from_utf8(&text).unwrap().contains(SECRET));
    for values in [&[][..], &["bad"], &[SECRET, SECRET]] {
        for (method, path) in [("GET", API), ("POST", "/admin/api/cron/teste/pause")] {
            let res = call(&app, method, path, values).await;
            assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
        }
    }
    assert!(!jobs.snapshot()[0].paused);
    jobs.shutdown().await;
}

#[tokio::test]
async fn authenticated_snapshot_uses_route_templates_and_no_raw_endpoints() {
    let (jobs, app) = fixture();
    call(&app, "GET", "/itens/segredo?key=privada", &[]).await;
    let res = call(&app, "GET", API, &[SECRET]).await;
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    let bytes = to_bytes(res.into_body(), 65536).await.unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    for key in ["internal.example.org", SECRET, "segredo", "privada"] {
        assert!(!text.contains(key));
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["http"]["requests"], 1);
    assert_eq!(value["http"]["routes"][0]["route"], "/itens/{id}");
    assert_eq!(value["services"][0]["name"], "api");
    assert_eq!(value["jobs"][0]["name"], "teste");
    jobs.shutdown().await;
}

#[tokio::test]
async fn task_actions_are_authenticated_and_limited_to_pause_resume() {
    let (jobs, app) = fixture();
    for action in ["pause", "resume", "delete"] {
        let path = format!("/admin/api/cron/teste/{action}");
        assert_eq!(
            call(&app, "GET", &path, &[SECRET]).await.status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
        let res = call(&app, "POST", &path, &[SECRET]).await;
        assert_eq!(
            res.status(),
            if action == "delete" {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::NO_CONTENT
            }
        );
        assert_eq!(jobs.snapshot()[0].paused, action == "pause");
    }
    assert_eq!(
        call(&app, "POST", "/admin/api/cron/ausente/pause", &[SECRET])
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    jobs.shutdown().await;
}

#[test]
fn invalid_or_weak_demo_tokens_are_rejected() {
    let obs = Observability::new("api", None, None).unwrap();
    for value in ["", "password", &"x".repeat(257), &" ".repeat(32)] {
        assert!(Admin::with_token("api", value, obs.clone()).is_err());
    }
}
