#![cfg(feature = "auth")]
#[path = "../examples/support/mod.rs"]
mod support;

use arara::{
    App, Router,
    auth::{Auth, IdentityStore, Provider, SqliteStore, User},
};
use axum::{Extension, Json, routing::get};
use reqwest::{
    Client, Response,
    header::{LOCATION, SET_COOKIE},
};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::net::TcpListener;
use url::Url;

struct Site {
    origin: String,
    http: Client,
    a: support::Mock,
    b: support::Mock,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Site {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn cookie(res: &Response, name: &str) -> String {
    let h = res
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap())
        .find(|s| s.starts_with(&format!("arara_{name}=")))
        .unwrap();
    assert!(h.contains("HttpOnly") && h.contains("SameSite=Lax") && h.contains("Path=/"));
    h.split(';').next().unwrap().into()
}

impl Site {
    async fn start(store: impl IdentityStore + 'static, ttl: u64) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (a, b) = tokio::join!(
            support::start(
                TcpListener::bind("127.0.0.1:0").await.unwrap(),
                &origin,
                "alpha"
            ),
            support::start(
                TcpListener::bind("127.0.0.1:0").await.unwrap(),
                &origin,
                "beta"
            )
        );
        let auth = Auth::builder(&origin, [7; 32], store)
            .session_ttl(Duration::from_secs(ttl))
            .provider(Provider::oidc("alpha", &a.issuer, "demo", "demo-secret"))
            .provider(Provider::oidc("beta", &b.issuer, "demo", "demo-secret"))
            .build()
            .unwrap();
        let protected = Router::new().route(
            "/private",
            get(|Extension(user): Extension<User>| async move { Json(user) })
                .post(|| async { "ok" }),
        );
        let high_trust = Router::new().route("/beta-only", get(|| async { "ok" }));
        assert!(
            auth.require_provider("unknown", high_trust.clone())
                .is_err()
        );
        let router = App::new()
            .merge(auth.routes())
            .merge(auth.protect(protected))
            .merge(auth.require_provider("beta", high_trust).unwrap())
            .into_router();
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        Self {
            origin,
            http: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build()
                .unwrap(),
            a,
            b,
            task,
        }
    }
    async fn get(&self, path: &str, cookies: &str) -> Response {
        let url = if path.starts_with('/') {
            format!("{}{path}", self.origin)
        } else {
            path.to_string()
        };
        self.http
            .get(url)
            .header("cookie", cookies)
            .send()
            .await
            .unwrap()
    }
    async fn post(&self, path: &str, sid: &str, csrf: &str) -> Response {
        self.http
            .post(format!("{}{path}", self.origin))
            .header("cookie", sid)
            .header("origin", &self.origin)
            .header("x-csrf-token", csrf)
            .send()
            .await
            .unwrap()
    }
    async fn begin(&self, name: &str, login: Option<(&str, &str)>) -> (String, String) {
        let res = if let Some((sid, token)) = login {
            self.post(&format!("/auth/{name}/link"), sid, token).await
        } else {
            self.get(&format!("/auth/{name}/login"), "").await
        };
        assert_eq!(res.status(), 303);
        let flow = cookie(&res, "flow");
        let url = Url::parse(res.headers()[LOCATION].to_str().unwrap()).unwrap();
        let fields: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(fields["response_type"], "code");
        assert_eq!(fields["code_challenge_method"], "S256");
        assert_eq!(
            fields["scope"]
                .split_ascii_whitespace()
                .filter(|s| *s == "openid")
                .count(),
            1
        );
        assert!(fields.contains_key("nonce") && fields.contains_key("state"));
        assert!(!fields.contains_key("code_verifier") && !fields.contains_key("client_secret"));
        let next = self.get(url.as_str(), "").await;
        assert_eq!(next.status(), 303);
        let cookies = if let Some((sid, _)) = login {
            format!("{flow}; {sid}")
        } else {
            flow
        };
        (next.headers()[LOCATION].to_str().unwrap().into(), cookies)
    }
    async fn enter(&self, name: &str, login: Option<(&str, &str)>) -> (String, Value) {
        let (cb, cookies) = self.begin(name, login).await;
        let response = self.get(&cb, &cookies).await;
        assert_eq!(response.status(), 303);
        assert_eq!(response.headers()[LOCATION], "/");
        assert_eq!(response.headers()["cache-control"], "private, no-store");
        let sid = cookie(&response, "sid");
        assert_eq!(
            self.get(&cb, &cookies).await.status(),
            400,
            "repetição do callback"
        );
        let me = self.get("/auth/me", &sid).await;
        assert_eq!(me.status(), 200);
        let json: Value = me.json().await.unwrap();
        assert_eq!(json.as_object().unwrap().len(), 4);
        assert!(!json.to_string().contains("ana@example.invalid"));
        assert_eq!(json["user_id"].as_str().unwrap().len(), 43);
        (sid, json)
    }
}

async fn link_roundtrip(site: &Site) {
    assert_eq!(site.get("/private", "").await.status(), 401);
    assert_eq!(site.get("/auth/nope/login", "").await.status(), 404);
    let (sid, me) = site.enter("alpha", None).await;
    let csrf = me["csrf_token"].as_str().unwrap();
    assert_eq!(me["providers"], json!(["alpha"]));
    assert_eq!(site.get("/private", &sid).await.status(), 200);
    assert_eq!(site.post("/private", &sid, "").await.status(), 403);
    assert_eq!(site.post("/private", &sid, csrf).await.status(), 200);
    assert_eq!(
        site.post("/auth/beta/link", &sid, "wrong").await.status(),
        403
    );
    assert_eq!(site.get("/auth/beta/login", &sid).await.status(), 409);
    assert_eq!(
        site.http
            .post(format!("{}/auth/beta/link", site.origin))
            .header("cookie", &sid)
            .header("origin", "https://elsewhere.invalid")
            .header("x-csrf-token", csrf)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let (linked, profile) = site.enter("beta", Some((&sid, csrf))).await;
    assert_eq!(profile["user_id"], me["user_id"]);
    assert_eq!(profile["providers"], json!(["alpha", "beta"]));
    assert_ne!(sid, linked);
    assert_eq!(site.get("/beta-only", &linked).await.status(), 403);
    assert_eq!(site.get("/private", &sid).await.status(), 401);
    assert_eq!(site.post("/auth/logout", &linked, csrf).await.status(), 403);
    let logout = site
        .http
        .post(format!("{}/auth/logout", site.origin))
        .header("cookie", &linked)
        .form(&[("csrf_token", profile["csrf_token"].as_str().unwrap())])
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), 303);
    assert_eq!(cookie(&logout, "sid"), "arara_sid=");
    assert_eq!(site.get("/auth/me", &linked).await.status(), 401);
    let (new_sid, back) = site.enter("beta", None).await;
    assert_eq!(site.get("/beta-only", &new_sid).await.status(), 200);
    assert_eq!(back["user_id"], me["user_id"]);
    assert_eq!(back["provider"], "beta");
}

#[tokio::test]
async fn login_link_rotate_logout_and_return() {
    let site = Site::start(SqliteStore::memory().unwrap(), 3600).await;
    link_roundtrip(&site).await;
}

#[tokio::test]
async fn same_email_does_not_merge_or_transfer_accounts() {
    let site = Site::start(SqliteStore::memory().unwrap(), 3600).await;
    let (sid, alice) = site.enter("alpha", None).await;
    let (_, bob) = site.enter("beta", None).await;
    assert_ne!(alice["user_id"], bob["user_id"]);
    let csrf = alice["csrf_token"].as_str().unwrap();
    let (cb, cookies) = site.begin("beta", Some((&sid, csrf))).await;
    assert_eq!(site.get(&cb, &cookies).await.status(), 409);
    site.b.set_subject("outro");
    let (cb, cookies) = site.begin("beta", Some((&sid, csrf))).await;
    assert_eq!(site.post("/auth/logout", &sid, csrf).await.status(), 303);
    assert_eq!(site.get(&cb, &cookies).await.status(), 400);
    let (_, other) = site.enter("beta", None).await;
    assert_ne!(alice["user_id"], other["user_id"]);
    assert_ne!(bob["user_id"], other["user_id"]);
}

#[tokio::test]
async fn reject_wrong_browser_provider_issuer_and_replay() {
    let site = Site::start(SqliteStore::memory().unwrap(), 3600).await;
    let (cb, cookies) = site.begin("alpha", None).await;
    assert_eq!(site.get(&cb, "").await.status(), 400);
    assert_eq!(
        site.get(&format!("{cb}&state=other"), &cookies)
            .await
            .status(),
        400
    );
    assert_eq!(
        site.get(&cb.replace("/alpha/", "/beta/"), &cookies)
            .await
            .status(),
        400
    );
    assert_eq!(site.get(&cb, &cookies).await.status(), 400);
    let (cb, cookies) = site.begin("alpha", None).await;
    assert_eq!(
        site.get(&format!("{cb}&iss=https://other.invalid"), &cookies)
            .await
            .status(),
        400
    );
    let (cb, cookies) = site.begin("alpha", None).await;
    let (first, second) = tokio::join!(site.get(&cb, &cookies), site.get(&cb, &cookies));
    let mut statuses = [first.status().as_u16(), second.status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [303, 400]);
}

#[tokio::test]
async fn reject_invalid_tokens() {
    let site = Site::start(SqliteStore::memory().unwrap(), 3600).await;
    for problem in [
        "nonce",
        "aud",
        "iss",
        "expired",
        "azp",
        "signature",
        "at_hash",
        "iat",
        "multi",
    ] {
        site.a.set_fault(problem);
        let (cb, cookies) = site.begin("alpha", None).await;
        let res = site.get(&cb, &cookies).await;
        assert_eq!(res.status(), 400, "{problem}");
        assert!(!res.headers().contains_key(SET_COOKIE));
    }
}

#[tokio::test]
async fn expires() {
    let site = Site::start(SqliteStore::memory().unwrap(), 1).await;
    let (sid, _) = site.enter("alpha", None).await;
    tokio::time::sleep(Duration::from_millis(1050)).await;
    assert_eq!(site.get("/private", &sid).await.status(), 401);
}

#[test]
fn reject_bad_settings() {
    let config = |origin: &str, issuer: &str| {
        Auth::builder(origin, [1; 32], SqliteStore::memory().unwrap())
            .provider(Provider::oidc("provider", issuer, "demo", "secret"))
            .build()
    };
    assert!(config("http://example.org", "https://id.example").is_err());
    assert!(config("https://app.example", "http://127.0.0.1").is_err());
    assert!(config("https://app.example", "https://user:pwd@id.example/").is_err());
    assert!(config("https://app.example/path", "https://id.example").is_err());
    assert!(config("https://app.example", "https://id.example/realms/prodam").is_ok());
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "requer PostgreSQL descartável migrado e ARARA_TEST_ACCOUNTS=1"]
async fn postgres_oidc() {
    assert_eq!(std::env::var("ARARA_TEST_ACCOUNTS").as_deref(), Ok("1"));
    let site = Site::start(arara::db::Postgres::from_env().await.unwrap(), 3600).await;
    link_roundtrip(&site).await;
}
#[cfg(feature = "oracle")]
#[tokio::test]
#[ignore = "requer Oracle descartável migrado e ARARA_TEST_ACCOUNTS=1"]
async fn oracle_oidc() {
    assert_eq!(std::env::var("ARARA_TEST_ACCOUNTS").as_deref(), Ok("1"));
    let site = Site::start(arara::db::Oracle::from_env().await.unwrap(), 3600).await;
    link_roundtrip(&site).await;
}
