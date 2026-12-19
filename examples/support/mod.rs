//! IdP de teste com login automático. Nunca use como provedor de produção.
//! Cada instância tem uma chave efêmera e aceita um único callback em loopback.

use axum::{
    Form, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64},
};
use rand::rngs::OsRng;
use rsa::{
    RsaPrivateKey,
    pkcs1v15::SigningKey,
    signature::{RandomizedSigner, SignatureEncoding},
    traits::PublicKeyParts,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{net::TcpListener, task::JoinHandle};
use url::Url;

pub struct Mock {
    pub issuer: String,
    state: Arc<Provider>,
    task: JoinHandle<()>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// Os controles são locais ao processo de teste, sem rotas de administração HTTP.
#[allow(dead_code)]
impl Mock {
    pub fn set_subject(&self, sub: &str) {
        self.state.user.lock().unwrap().subject = sub.into();
    }

    pub fn set_fault(&self, fault: &str) {
        assert!(matches!(
            fault,
            "" | "nonce"
                | "aud"
                | "iss"
                | "expired"
                | "azp"
                | "signature"
                | "at_hash"
                | "iat"
                | "multi"
        ));
        self.state.user.lock().unwrap().fault = fault.into();
    }
}

struct Provider {
    issuer: String,
    callback: Url,
    key: SigningKey<Sha256>,
    user: Mutex<User>,
    codes: Mutex<HashMap<String, Grant>>,
}

#[derive(Clone)]
struct User {
    subject: String,
    fault: String,
}

struct Grant {
    nonce: String,
    challenge: String,
    expires: Instant,
}

pub async fn start(listener: TcpListener, origin: &str, name: &str) -> Mock {
    let addr = listener.local_addr().unwrap();
    assert!(addr.ip().is_loopback(), "O IdP fictício só aceita loopback");
    let rp = Url::parse(origin).unwrap();
    assert_eq!(rp.scheme(), "http");
    assert_eq!(rp.host_str(), Some("127.0.0.1"));
    assert_eq!(rp.origin().ascii_serialization(), origin);
    assert!(
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    );

    let issuer = format!("http://{addr}");
    let key = tokio::task::spawn_blocking(|| {
        SigningKey::new(RsaPrivateKey::new(&mut OsRng, 2048).unwrap())
    })
    .await
    .unwrap();
    let state = Arc::new(Provider {
        issuer: issuer.clone(),
        callback: rp.join(&format!("auth/{name}/callback")).unwrap(),
        key,
        user: Mutex::new(User {
            subject: "usuario-demo".into(),
            fault: String::new(),
        }),
        codes: Mutex::default(),
    });
    let app = Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/jwks", get(jwks))
        .route("/authorize", get(authorize))
        .route("/token", post(token))
        .with_state(state.clone());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Mock {
        issuer,
        state,
        task,
    }
}

async fn discovery(State(p): State<Arc<Provider>>) -> Json<Value> {
    Json(json!({
        "issuer": p.issuer,
        "authorization_endpoint": format!("{}/authorize", p.issuer),
        "token_endpoint": format!("{}/token", p.issuer),
        "jwks_uri": format!("{}/jwks", p.issuer),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code"],
        "subject_types_supported": ["public"],
        "scopes_supported": ["openid", "email", "profile"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic"]
    }))
}

async fn jwks(State(p): State<Arc<Provider>>) -> Json<Value> {
    let key = p.key.as_ref();
    Json(json!({"keys": [{
        "kid": "local", "kty": "RSA", "alg": "RS256", "use": "sig",
        "n": B64.encode(key.n().to_bytes_be()), "e": B64.encode(key.e().to_bytes_be())
    }]}))
}

#[derive(Deserialize)]
struct Authorize {
    client_id: String,
    redirect_uri: String,
    response_type: String,
    scope: String,
    nonce: String,
    state: String,
    code_challenge_method: String,
    code_challenge: String,
}

fn random_string() -> String {
    B64.encode(rand::random::<[u8; 32]>())
}

async fn authorize(
    State(p): State<Arc<Provider>>,
    Query(q): Query<Authorize>,
) -> Result<Redirect, StatusCode> {
    if q.client_id != "demo"
        || q.redirect_uri != p.callback.as_str()
        || q.response_type != "code"
        || !q.scope.split_ascii_whitespace().any(|s| s == "openid")
        || q.nonce.is_empty()
        || q.state.is_empty()
        || q.code_challenge_method != "S256"
        || !matches!(B64.decode(&q.code_challenge), Ok(bytes) if bytes.len() == 32)
    {
        return Err(StatusCode::BAD_REQUEST);
    }

    let code = random_string();
    let now = Instant::now();
    let mut codes = p.codes.lock().unwrap();
    codes.retain(|_, grant| grant.expires > now);
    if codes.len() >= 256 {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    codes.insert(
        code.clone(),
        Grant {
            challenge: q.code_challenge,
            nonce: q.nonce,
            expires: now + Duration::from_secs(60),
        },
    );
    let mut target = p.callback.clone();
    target
        .query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &q.state);
    Ok(Redirect::to(target.as_str()))
}

#[derive(Deserialize)]
struct Exchange {
    grant_type: String,
    code: String,
    redirect_uri: String,
    code_verifier: String,
}

async fn token(
    State(p): State<Arc<Provider>>,
    headers: HeaderMap,
    Form(q): Form<Exchange>,
) -> Response {
    let basic = format!("Basic {}", STANDARD.encode("demo:demo-secret"));
    if headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        != Some(&basic)
    {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "invalid_client"})),
        )
            .into_response();
    }
    let grant = p.codes.lock().unwrap().remove(&q.code);
    let Some(grant) = grant.filter(|g| {
        g.expires > Instant::now()
            && q.grant_type == "authorization_code"
            && q.redirect_uri == p.callback.as_str()
            && (43..=128).contains(&q.code_verifier.len())
            && B64.encode(Sha256::digest(q.code_verifier.as_bytes())) == g.challenge
    }) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_grant"})),
        )
            .into_response();
    };

    let user = p.user.lock().unwrap().clone();
    let json = tokio::task::spawn_blocking(move || issue(&p, grant, user))
        .await
        .unwrap();
    ([(header::CACHE_CONTROL, "no-store")], Json(json)).into_response()
}

fn issue(p: &Provider, grant: Grant, user: User) -> Value {
    let access_token = random_string();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut claims = json!({
        "iss": p.issuer, "sub": user.subject, "aud": "demo", "azp": "demo",
        "nonce": grant.nonce, "iat": now, "exp": now + 300, "auth_time": now,
        "at_hash": B64.encode(&Sha256::digest(access_token.as_bytes())[..16]),
        "name": "Ana Silva", "email": "ana@example.invalid", "email_verified": "true"
    });
    match user.fault.as_str() {
        "nonce" => claims["nonce"] = json!("other"),
        "aud" => claims["aud"] = json!("other"),
        "iss" => claims["iss"] = json!("https://other.invalid"),
        "expired" => claims["exp"] = json!(now - 600),
        "azp" => claims["azp"] = json!("other"),
        "at_hash" => claims["at_hash"] = json!(B64.encode([0; 16])),
        "iat" => claims["iat"] = json!(now + 600),
        "multi" => claims["aud"] = json!(["demo", "other"]),
        _ => {}
    }
    let header = json!({"alg": "RS256", "kid": "local", "typ": "JWT"});
    let signed = format!(
        "{}.{}",
        B64.encode(header.to_string()),
        B64.encode(claims.to_string())
    );
    let mut signature = p.key.sign_with_rng(&mut OsRng, signed.as_bytes()).to_vec();
    if user.fault == "signature" {
        signature[0] ^= 1;
    }
    json!({
        "access_token": access_token, "token_type": "Bearer", "expires_in": 300,
        "id_token": format!("{signed}.{}", B64.encode(signature))
    })
}
