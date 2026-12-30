use super::*;
use crate::App;
use axum::{
    Extension, Router,
    body::{Body, to_bytes},
    routing::get,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{EncodingKey, Header, encode};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::{Value, json};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};
use tower::ServiceExt;

struct Realm {
    auth: Keycloak,
    issuer: String,
    calls: Arc<AtomicUsize>,
    keys: Arc<Mutex<Value>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Realm {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn signing_key() -> &'static RsaPrivateKey {
    static PRIVATE: OnceLock<RsaPrivateKey> = OnceLock::new();
    PRIVATE.get_or_init(|| RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048).unwrap())
}

fn jwk(kid: &str) -> Value {
    let key = signing_key();
    json!({
        "kty": "RSA", "alg": "RS256", "kid": kid, "use": "sig",
        "n": URL_SAFE_NO_PAD.encode(key.n().to_bytes_be()),
        "e": URL_SAFE_NO_PAD.encode(key.e().to_bytes_be()),
    })
}

impl Realm {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let issuer = format!("http://{}/auth/realms/test", listener.local_addr().unwrap());
        let auth = Keycloak::new(&issuer, "api", "loja").unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let keys = Arc::new(Mutex::new(json!({"keys": [jwk("a")]})));
        let (count, public) = (calls.clone(), keys.clone());
        let router = Router::new().route(
            "/auth/realms/test/protocol/openid-connect/certs",
            get(move || async move {
                count.fetch_add(1, Ordering::SeqCst);
                Json(public.lock().await.clone())
            }),
        );
        let task = tokio::spawn(async { axum::serve(listener, router).await.unwrap() });
        Self {
            auth,
            issuer,
            calls,
            keys,
            task,
        }
    }

    fn claims(&self) -> Value {
        json!({
            "sub": "123", "aud": ["account", "api"], "iss": self.issuer,
            "exp": get_current_timestamp()+60, "typ": "Bearer",
            "realm_access": {"roles": ["admin", "produtos:write"]},
            "resource_access": {
                "outra-api": {"roles": ["produtos:delete"]},
                "loja": {"roles": ["produtos:read", "realm:literal"]}
            }
        })
    }
}

fn headers(kid: &str, claims: &Value) -> HeaderMap {
    let key = signing_key().to_pkcs1_der().unwrap();
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some(kid.to_owned());
    let token = encode(&header, claims, &EncodingKey::from_rsa_der(key.as_bytes())).unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    headers
}

#[test]
fn checks_configuration_and_key_metadata() {
    for url in [
        "http://keycloak.example/realms/app",
        "http://localhost.example/realms/app",
        "https://user:secret@keycloak.example/realms/app",
        "https://keycloak.example/realms/app?other",
        "https://keycloak.example/realms/app#other",
        "https://keycloak.example/realms/app/",
    ] {
        assert!(certs_url(url).is_none());
    }
    assert!(certs_url("http://[::1]:8080/realms/local").is_some());
    assert!(certs_url("https://keycloak.example/realms/app").is_some());
    assert!(Keycloak::new("https://example.org/realms/k", "", "x").is_err());
    for (k, v) in [
        ("alg", json!("RS384")),
        ("use", json!("enc")),
        ("key_ops", json!(["sign"])),
        ("kty", json!("EC")),
    ] {
        let mut key = jwk("a");
        key[k] = v;
        assert!(parse_jwks(json!({"keys":[key]}).to_string().as_bytes()).is_none());
    }
    assert!(parse_jwks(json!({"keys":[jwk("a"),jwk("a")]}).to_string().as_bytes()).is_none());
}

#[tokio::test]
async fn restricts_each_namespace_and_exposes_identity_through_middleware() {
    let realm = Realm::start().await;
    let headers = headers("a", &realm.claims());
    let auth = &realm.auth;
    let user = auth.authorize(&headers, "produtos:read").await.unwrap();
    assert_eq!(user.issuer, realm.issuer);
    assert!(user.has_role("realm:admin"));
    assert!(!user.has_role("realm:literal"));
    assert!(
        auth.authorize_client(&headers, "realm:literal")
            .await
            .is_ok()
    );
    assert_eq!(
        auth.authorize_client(&headers, "realm:admin").await.err(),
        Some(Denied::Forbidden)
    );
    for denied in [
        "admin",
        "produtos:write",
        "produtos:delete",
        "realm:produtos:read",
    ] {
        assert_eq!(
            auth.authorize(&headers, denied).await.err(),
            Some(Denied::Forbidden)
        );
    }
    let api = |role| {
        App::new()
            .before(auth.require(role))
            .get(
                "/",
                |Extension(p): Extension<Principal>| async move { p.sub },
            )
            .into_router()
    };
    let request = || {
        let mut req = Request::new(Body::empty());
        *req.headers_mut() = headers.clone();
        req
    };
    let ok = api("produtos:read").oneshot(request()).await.unwrap();
    assert_eq!(to_bytes(ok.into_body(), 10).await.unwrap(), "123");
    let missing = api("produtos:read")
        .oneshot(Request::new(Body::empty()))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(missing.headers()[header::WWW_AUTHENTICATE], "Bearer");
    let denied = api("admin").oneshot(request()).await.unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert_eq!(realm.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn protected_route_only_accepts_roles_from_its_own_client() {
    let realm = Realm::start().await;
    let api = App::new()
        .before(realm.auth.require("produtos:read"))
        .get("/", || async { "ok" })
        .into_router();
    let mut claims = realm.claims();
    for (client, status) in [
        ("outra-api", StatusCode::FORBIDDEN),
        ("loja", StatusCode::OK),
    ] {
        claims["resource_access"] = json!({(client): {"roles": ["produtos:read"]}});
        let mut request = Request::new(Body::empty());
        *request.headers_mut() = headers("a", &claims);
        let response = api.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), status, "client {client}");
    }
}

#[tokio::test]
async fn requires_signed_access_token_for_this_issuer_and_audience() {
    let realm = Realm::start().await;
    let auth = &realm.auth;
    for (key, value) in [
        ("aud", json!("account")),
        ("aud", Value::Null),
        ("iss", json!("https://other/realms/test")),
        ("sub", json!(" ")),
        ("exp", json!(get_current_timestamp())),
        ("nbf", json!(get_current_timestamp() + 3600)),
        ("nbf", json!("not-a-date")),
        ("typ", json!("ID")),
    ] {
        let mut claims = realm.claims();
        claims[key] = value;
        let headers = headers("a", &claims);
        assert_eq!(
            auth.authenticate(&headers).await.err(),
            Some(Denied::Unauthorized)
        );
    }
    let mut claims = realm.claims();
    claims["aud"] = json!("api");
    let mut sent = headers("a", &claims);
    assert!(auth.authenticate(&sent).await.is_ok());
    let token = sent[header::AUTHORIZATION].to_str().unwrap().to_owned();
    let (signed, sig) = token.rsplit_once('.').unwrap();
    let altered = format!(
        "{signed}.{}{}",
        if sig.starts_with('a') { 'b' } else { 'a' },
        &sig[1..]
    );
    sent.insert(header::AUTHORIZATION, altered.parse().unwrap());
    assert_eq!(
        auth.authenticate(&sent).await.err(),
        Some(Denied::Unauthorized)
    );
    sent.insert(header::AUTHORIZATION, token.parse().unwrap());
    sent.append(header::AUTHORIZATION, token.parse().unwrap());
    assert_eq!(
        auth.authenticate(&sent).await.err(),
        Some(Denied::Unauthorized)
    );
}

#[tokio::test]
async fn coalesces_refreshes_and_expires_stale_keys() {
    let realm = Realm::start().await;
    let a = headers("a", &realm.claims());
    let b = headers("b", &realm.claims());
    let auth = &realm.auth;
    let (first, second) = tokio::join!(auth.authenticate(&a), auth.authenticate(&a));
    assert!(first.is_ok() && second.is_ok());
    *realm.keys.lock().await = json!({"keys":[jwk("b")]});
    assert_eq!(
        auth.authenticate(&b).await.err(),
        Some(Denied::Unauthorized)
    );
    assert_eq!(realm.calls.load(Ordering::SeqCst), 1);
    *auth.0.refresh.lock().await = None;
    assert!(auth.authenticate(&b).await.is_ok());
    assert_eq!(
        auth.authenticate(&a).await.err(),
        Some(Denied::Unauthorized)
    );
    assert_eq!(realm.calls.load(Ordering::SeqCst), 2);
    *realm.keys.lock().await = json!({"keys":[]});
    auth.0.cache.write().await.fetched = None;
    *auth.0.refresh.lock().await = None;
    assert_eq!(auth.authenticate(&b).await.err(), Some(Denied::Unavailable));
    assert_eq!(auth.authenticate(&b).await.err(), Some(Denied::Unavailable));
    assert_eq!(realm.calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn rejects_invalid_headers_before_fetching_keys() {
    let realm = Realm::start().await;
    let mut header = Header::new(Algorithm::HS256);
    header.kid = Some("a".to_owned());
    let hmac = encode(
        &header,
        &realm.claims(),
        &EncodingKey::from_secret(b"test-only"),
    )
    .unwrap();
    for value in ["Basic xyz", "Bearer invalid", &format!("Bearer {hmac}")] {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, value.parse().unwrap());
        assert_eq!(
            realm.auth.authenticate(&headers).await.err(),
            Some(Denied::Unauthorized)
        );
    }
    assert_eq!(realm.calls.load(Ordering::SeqCst), 0);
}
