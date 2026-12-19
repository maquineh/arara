#![cfg(feature = "admin")]

use arara::{
    App, Router,
    admin::{Admin, ClusterError},
    axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    },
    observability::Observability,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const TOKEN: &str = "localTestOnlyAccessClusterNode0001";

fn panel(service: &str) -> (Admin, Observability) {
    let obs = Observability::new(service, None, None).unwrap();
    let admin = Admin::with_token(service, TOKEN, obs.clone()).unwrap();
    (admin, obs)
}

fn replica(url: &str, prefix: &str, name: &str, id: &str) -> Router {
    let (admin, obs) = panel(name);
    let routes = admin.cluster(url, prefix, Some(id)).unwrap().router();
    obs.instrument(
        App::new()
            .get("/interno/:id", async || "token privado")
            .get("/falha", async || StatusCode::INTERNAL_SERVER_ERROR)
            .merge(routes),
    )
    .into_router()
}

async fn overview(app: &Router, authenticated: bool) -> Value {
    let mut request = Request::builder().uri("/admin/api/overview");
    if authenticated {
        request = request.header("Authorization", format!("Bearer {TOKEN}"));
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    if !authenticated {
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        return Value::Null;
    }
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn configuration_rejects_invalid_labels_and_never_echoes_secrets() {
    for value in ["", "node:1", "node/foo", "<script>", "🚀", &"x".repeat(129)] {
        let (admin, _) = panel("loja");
        assert!(matches!(
            admin.cluster("redis://localhost", "demo", Some(value)),
            Err(ClusterError::Id)
        ));
    }
    let (admin, _) = panel("loja");
    let result = admin.cluster("https://alice:secret@invalid.example.org", "demo", None);
    let Err(err @ ClusterError::Redis) = result else {
        panic!("URL inválida aceita")
    };
    assert!(!format!("{err:?} {err}").contains("secret"));
}

#[tokio::test]
async fn absent_or_unreachable_redis_keeps_local_panel_available() {
    let (admin, _) = panel("loja");
    assert!(overview(&admin.router(), true).await["cluster"].is_null());
    // Porta ocupada por um listener sem servidor Redis.
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app = replica(
        &format!("redis://{}", socket.local_addr().unwrap()),
        "teste",
        "loja",
        "node-1",
    );
    let value = overview(&app, true).await;
    assert_eq!(value["cluster"]["unavailable"], true);
    assert_eq!(value["http"]["requests"], 0);
}

#[tokio::test]
#[ignore = "requer ARARA_REDIS_TEST_URL em um Redis descartável com suporte a EVAL"]
async fn redis_cluster_uses_heartbeats_scope_weighted_averages_and_expiration() {
    let url = std::env::var("ARARA_REDIS_TEST_URL").unwrap();
    let prefix = format!("test-{:032x}", rand::random::<u128>());
    let app_a = replica(&url, &prefix, "loja", "node-a");
    let app_b = replica(&url, &prefix, "loja", "node-b");
    let other = replica(&url, &prefix, "pessoas", "node-c");
    let env = replica(&url, &format!("{prefix}-env"), "loja", "node-d");
    overview(&app_a, false).await;
    for (app, path) in [
        (&app_a, "/interno/privado?secret=321"),
        (&app_b, "/falha"),
        (&app_b, "/interno/teste"),
    ] {
        let _ = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
    }
    let cluster = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let result = overview(&app_a, true).await;
            let view = &result["cluster"];
            if view["active"] == 2 && view["requests"] == 3 {
                break view.clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(cluster["errors"], 1);
    let instances = cluster["instances"].as_array().unwrap();
    assert_eq!(instances.len(), 2);
    assert_eq!(instances[0]["id"], "node-a");
    assert_eq!(instances[0]["local"], true);
    assert_eq!(instances[1]["id"], "node-b");
    assert_eq!(instances[1]["local"], false);
    let avg = instances
        .iter()
        .map(|item| item["requests"].as_f64().unwrap() * item["avg_ms"].as_f64().unwrap())
        .sum::<f64>()
        / 3.0;
    assert!((cluster["avg_ms"].as_f64().unwrap() - avg).abs() < 0.0001);
    for app in [&other, &env] {
        assert_eq!(overview(app, true).await["cluster"]["active"], 1);
    }
    let mut redis = redis::Client::open(url.as_str())
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let key = format!("{prefix}:admin:v1:{{{:x}}}", Sha256::digest(b"loja"));
    let index = format!("{key}:members");
    let samples = format!("{key}:samples");
    let entries: Vec<(String, String)> = redis::cmd("HGETALL")
        .arg(&samples)
        .query_async(&mut redis)
        .await
        .unwrap();
    assert_eq!(entries.len(), 2);
    for (_, payload) in &entries {
        for secret in [
            TOKEN, "interno", "secret", "privado", "/falha", "routes", "jobs",
        ] {
            assert!(!payload.contains(secret));
        }
    }
    for name in [&index, &samples] {
        let ttl: i64 = redis::cmd("TTL")
            .arg(name)
            .query_async(&mut redis)
            .await
            .unwrap();
        assert!((1..=30).contains(&ttl));
    }
    // Simula a passagem do tempo só no registro de uma réplica encerrada.
    drop(app_b);
    let (node_b, _) = entries
        .iter()
        .find(|(_, payload)| payload.contains("node-b"))
        .unwrap();
    let (now, _): (i64, i64) = redis::cmd("TIME").query_async(&mut redis).await.unwrap();
    for (delay, count) in [(16, 1), (31, 0)] {
        redis::cmd("ZADD")
            .arg(&index)
            .arg(now - delay)
            .arg(node_b)
            .query_async::<()>(&mut redis)
            .await
            .unwrap();
        let result = overview(&app_a, true).await;
        let view = &result["cluster"];
        assert_eq!(view["active"], 1);
        assert_eq!(view["stale"], count);
        assert_eq!(view["requests"], 1);
        assert_eq!(view["errors"], 0);
        assert_eq!(view["instances"].as_array().unwrap().len(), 1 + count);
    }
}
