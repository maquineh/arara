#![cfg(feature = "vault")]

use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use arara::vault::{Vault, VaultError};
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    response::Redirect,
    routing::{get, post},
};
use serde_json::{Value, json};

type Options = BTreeMap<String, String>;

struct TestCredential(PathBuf);
impl TestCredential {
    fn new(token: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("arara-vault-{:032x}", rand::random::<u128>()));
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        writeln!(options.open(&path).unwrap(), "{token}").unwrap();
        Self(path)
    }
    fn options(&self, addr: &str, path: &str) -> Options {
        Options::from([
            ("ADDR".into(), addr.into()),
            ("PATH".into(), path.into()),
            ("DEV_HTTP".into(), "1".into()),
            ("TOKEN_FILE".into(), self.0.display().to_string()),
        ])
    }
}
impl Drop for TestCredential {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

async fn listen(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

fn kv(data: Value) -> Value {
    json!({"data": {"data": data,
        "metadata": {"version": 1, "destroyed": false, "deletion_time": ""}}})
}

#[test]
fn denies_unsafe_origins_traversal_auth_conflicts_and_typos() {
    let file = TestCredential::new("fixture");
    let options = file.options("http://127.0.0.1:8200", "loja/api");
    for (key, value) in [
        ("ADDR", "http://localhost:8200"),
        ("ADDR", "http://10.0.0.1"),
        ("ADDR", "http://127.0.0.1/api/.."),
        ("ADDR", "http://user:pwd@127.0.0.1"),
        ("ADDR", "http://127.0.0.1?token"),
        ("ADDR", "http://127.0.0.1#token"),
        ("ADDR", "file:///etc/passwd"),
        ("DEV_HTTP", "0"),
        ("DEV_HTTP", "true"),
        ("PATH", "loja/../app"),
        ("PATH", "loja//app"),
        ("PATH", "%2E%2E"),
        ("PATH", "/app"),
        ("PATH", "app?version=2"),
        ("MOUNT", "secret/data"),
        ("K8S_ROLE", "app"),
        ("K8S_JWT_FILE", "foo"),
        ("TOKEN_FILE", " "),
        ("TOKEN", "unexpected"),
        ("REQUIRED", "ARARA_DEV_NO_AUTH"),
    ] {
        let mut bad = options.clone();
        bad.insert(key.into(), value.into());
        assert!(
            matches!(Vault::from_options(bad), Err(VaultError::Configuration)),
            "{key}"
        );
    }
}

#[tokio::test]
async fn reads_token_again_and_requires_every_configured_key() {
    let addr = listen(Router::new().route(
        "/v1/loja/data/prod/api",
        get(|headers: HeaderMap| async move {
            assert_eq!(headers["x-vault-request"], "true");
            let expected = match headers["x-vault-token"].to_str().unwrap() {
                "first" => "first-result",
                "second" => "second-result",
                _ => panic!("token inesperado"),
            };
            Json(kv(json!({"ARARA_AUDIT_KEY": expected})))
        }),
    ))
    .await;
    let file = TestCredential::new("first");
    let mut options = file.options(&addr, "prod/api");
    options.insert("MOUNT".into(), "loja".into());
    options.insert("REQUIRED".into(), "ARARA_AUDIT_KEY".into());
    let vault = Vault::from_options(options.clone()).unwrap();
    assert_eq!(
        vault.read().await.unwrap().get("ARARA_AUDIT_KEY"),
        Some("first-result")
    );
    fs::write(&file.0, "second\r\n").unwrap();
    assert_eq!(
        vault.read().await.unwrap().get("ARARA_AUDIT_KEY"),
        Some("second-result")
    );
    options.insert(
        "REQUIRED".into(),
        "ARARA_AUDIT_KEY, ARARA_POSTGRES_URL".into(),
    );
    assert!(matches!(
        Vault::from_options(options).unwrap().read().await,
        Err(VaultError::Secret)
    ));
    fs::write(&file.0, "bad\nX-Header: value").unwrap();
    assert!(matches!(vault.read().await, Err(VaultError::Credential)));
}

#[tokio::test]
async fn kubernetes_login_exchanges_jwt_for_client_token() {
    let app = Router::new()
        .route(
            "/v1/auth/cluster/login",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                assert!(headers.get("x-vault-token").is_none());
                assert_eq!(body, json!({"role": "api", "jwt": "test.jwt.here"}));
                Json(json!({"auth": {"client_token":"test-client-token"}}))
            }),
        )
        .route(
            "/v1/secret/data/loja",
            get(|headers: HeaderMap| async move {
                assert_eq!(headers["x-vault-token"], "test-client-token");
                Json(kv(json!({"ARARA_ORACLE_PASSWORD":"sample"})))
            }),
        );
    let addr = listen(app).await;
    let file = TestCredential::new("test.jwt.here");
    let mut options = file.options(&addr, "loja");
    let path = options.remove("TOKEN_FILE").unwrap();
    options.insert("K8S_ROLE".into(), "api".into());
    options.insert("K8S_MOUNT".into(), "cluster".into());
    options.insert("K8S_JWT_FILE".into(), path);
    let kv = Vault::from_options(options).unwrap().read().await.unwrap();
    assert_eq!(kv.get("ARARA_ORACLE_PASSWORD"), Some("sample"));
    assert_eq!(kv.get("ARARA_ORACLE_USER"), None);
}

#[tokio::test]
async fn rejects_forbidden_keys_and_malformed_or_destroyed_secrets() {
    let mut deleted = kv(json!({"ARARA_POSTGRES_URL":"sample"}));
    deleted["data"]["metadata"]["destroyed"] = true.into();
    let file = TestCredential::new("test");
    for (body, expected) in [
        (kv(json!({})), VaultError::Secret),
        (
            kv(json!({"LD_PRELOAD": "never", "ARARA_AUDIT_KEY": "sample"})),
            VaultError::Secret,
        ),
        (kv(json!({"ARARA_DEV_NO_AUTH": "1"})), VaultError::Secret),
        (
            kv(json!({"ARARA_VAULT_PATH": "recursive"})),
            VaultError::Secret,
        ),
        (kv(json!({"ARARA_REDIS_URL": ""})), VaultError::Secret),
        (kv(json!({"ARARA_REDIS_URL": "x\u{0}"})), VaultError::Secret),
        (kv(json!({"ARARA_AUDIT_KEY": 0})), VaultError::Response),
        (
            json!({"data":{"ARARA_AUDIT_KEY":"v1"}}),
            VaultError::Response,
        ),
        (
            kv(json!({"ARARA_AUDIT_KEY": "x".repeat(128*1024)})),
            VaultError::Response,
        ),
        (deleted, VaultError::Unavailable),
    ] {
        let addr = listen(Router::new().fallback(move || async move { Json(body) })).await;
        let vault = Vault::from_options(file.options(&addr, "api")).unwrap();
        assert_eq!(vault.read().await.err(), Some(expected));
    }
}

#[tokio::test]
async fn blocks_redirects_and_never_propagates_error_payloads() {
    let redirected = Arc::new(AtomicUsize::new(0));
    let hook = redirected.clone();
    let app = Router::new()
        .route(
            "/v1/secret/data/redirect",
            get(|| async { Redirect::temporary("/trap") }),
        )
        .route(
            "/trap",
            get(move || async move {
                hook.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .route(
            "/v1/secret/data/denied",
            get(|| async { (StatusCode::FORBIDDEN, "sensitive-body") }),
        );
    let addr = listen(app).await;
    let file = TestCredential::new("sensitive-token");
    for (path, expected) in [
        ("denied", VaultError::Denied),
        ("redirect", VaultError::Unavailable),
    ] {
        let vault = Vault::from_options(file.options(&addr, path)).unwrap();
        let error = vault.read().await.err().unwrap();
        assert_eq!(error, expected);
        assert!(!format!("{error:?} {error}").contains("sensitive"));
    }
    assert_eq!(redirected.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn stops_waiting_for_an_unresponsive_vault() {
    let addr = listen(Router::new().fallback(std::future::pending::<StatusCode>)).await;
    let file = TestCredential::new("fixture");
    let vault = Vault::from_options(file.options(&addr, "api")).unwrap();
    let result = tokio::time::timeout(std::time::Duration::from_secs(8), vault.read()).await;
    assert!(matches!(result, Ok(Err(VaultError::Transport))));
}
