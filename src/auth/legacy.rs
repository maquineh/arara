//! Perfil fechado de OpenID Authentication 2.0, com verificação direta (§11.4.2).
//! A autoridade é configurada localmente. Nunca resolvemos URLs do callback.

use super::AuthError;
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{NaiveDateTime, Utc};
use openidconnect::reqwest::{Client, StatusCode, redirect::Policy};
use openidconnect::url::{Url, form_urlencoded};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

const NS: &str = "http://specs.openid.net/auth/2.0";
const SELECT: &str = "http://specs.openid.net/auth/2.0/identifier_select";
const REQUIRED: [&str; 6] = [
    "op_endpoint",
    "return_to",
    "response_nonce",
    "assoc_handle",
    "claimed_id",
    "identity",
];
const MAX_AGE: i64 = 300;
const MAX_NONCES: usize = 8192;

type Fields = HashMap<String, String>;

/// Provedor legado de confiança, sem descoberta dinâmica nem delegação.
///
/// O administrador precisa confirmar que o provedor controla todos os
/// identificadores sob o prefixo e que nunca os reatribui. Veja docs/openid2.md.
#[derive(Clone)]
pub struct OpenId2 {
    name: String,
    endpoint: Url,
    prefix: String,
    issuer: String,
    http: Client,
    seen: Arc<Mutex<HashMap<String, i64>>>,
}

impl OpenId2 {
    /// Exige um endpoint e um prefixo de diretório HTTPS canônicos da mesma origem.
    pub fn new(name: &str, endpoint: &str, identity_prefix: &str) -> Result<Self, AuthError> {
        let endpoint = configured_url(endpoint)?;
        let prefix = configured_url(identity_prefix)?;
        if !super::valid_name(name)
            || endpoint.as_str().len() + "openid2:".len() > 512
            || endpoint.origin() != prefix.origin()
            || !prefix.path().ends_with('/')
        {
            return Err(AuthError::Configuration);
        }
        let http = Client::builder()
            .https_only(true)
            .redirect(Policy::none())
            .timeout(Duration::from_secs(6))
            .build()
            .map_err(|_| AuthError::Configuration)?;
        Ok(Self {
            name: name.to_owned(),
            issuer: format!("openid2:{endpoint}"),
            endpoint,
            prefix: prefix.into(),
            http,
            seen: Arc::default(),
        })
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn issuer(&self) -> &str {
        &self.issuer
    }

    fn callback(&self, origin: &str, state: &str) -> String {
        format!("{origin}/auth/{}/callback?state={state}", self.name)
    }

    pub(super) fn authorize(&self, origin: &str, state: &str) -> String {
        let mut url = self.endpoint.clone();
        url.query_pairs_mut()
            .append_pair("openid.ns", NS)
            .append_pair("openid.mode", "checkid_setup")
            .append_pair("openid.realm", &format!("{origin}/"))
            .append_pair("openid.return_to", &self.callback(origin, state))
            .append_pair("openid.claimed_id", SELECT)
            .append_pair("openid.identity", SELECT);
        url.into()
    }

    pub(super) async fn verify(
        &self,
        origin: &str,
        state: &str,
        raw_query: &str,
    ) -> Result<String, AuthError> {
        let mut fields = parse_assertion(raw_query, state)?;
        let field = |key: &str| {
            fields
                .get(key)
                .map(String::as_str)
                .ok_or(AuthError::Invalid)
        };
        let claimed = field("openid.claimed_id")?;
        let Some(local_id) = claimed.strip_prefix(&self.prefix) else {
            return Err(AuthError::Invalid);
        };
        // Um segmento não reservado. Nada de percent-encoding, ../, query ou fragmentos.
        if local_id.is_empty()
            || local_id.len() > 255
            || matches!(local_id, "." | "..")
            || !local_id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'~'))
            || claimed == self.endpoint.as_str()
            || field("openid.identity")? != claimed
            || field("openid.ns")? != NS
            || field("openid.mode")? != "id_res"
            || field("openid.op_endpoint")? != self.endpoint.as_str()
            || field("openid.return_to")? != self.callback(origin, state)
        {
            return Err(AuthError::Invalid);
        }
        let mut signed = HashSet::new();
        for key in field("openid.signed")?.split(',') {
            if key.is_empty()
                || !signed.insert(key)
                || !fields.contains_key(&format!("openid.{key}"))
            {
                return Err(AuthError::Invalid);
            }
        }
        if !REQUIRED.iter().all(|k| signed.contains(k))
            || field("openid.assoc_handle")?.len() > 255
            || !matches!(
                STANDARD
                    .decode(field("openid.sig")?)
                    .map_err(|_| AuthError::Invalid)?
                    .len(),
                20 | 32
            )
        {
            return Err(AuthError::Invalid);
        }
        let claimed = claimed.to_owned();
        let nonce = field("openid.response_nonce")?.to_owned();
        let issued = nonce_time(&nonce)?;
        if !fresh(issued, Utc::now().timestamp()) {
            return Err(AuthError::Invalid);
        }
        fields.insert("openid.mode".into(), "check_authentication".into());
        self.check_direct(&fields).await?;

        // Só há inserção depois da validação pelo OP. A seção crítica evita que
        // dois retornos concorrentes sejam aceitos, sem manter o lock durante I/O.
        let mut seen = self.seen.lock().map_err(|_| AuthError::Upstream)?;
        let now = Utc::now().timestamp();
        seen.retain(|_, expires| *expires >= now);
        if !fresh(issued, now) || seen.contains_key(&nonce) {
            return Err(AuthError::Invalid);
        }
        if seen.len() >= MAX_NONCES {
            return Err(AuthError::Upstream);
        }
        seen.insert(nonce, issued + MAX_AGE);
        Ok(claimed)
    }

    async fn check_direct(&self, fields: &Fields) -> Result<(), AuthError> {
        // Sempre ao endpoint da configuração local, sem seguir redirecionamentos.
        let mut resp = self
            .http
            .post(self.endpoint.clone())
            .form(fields)
            .send()
            .await
            .map_err(|_| AuthError::Upstream)?;
        if resp.status() != StatusCode::OK {
            return Err(AuthError::Upstream);
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|_| AuthError::Upstream)? {
            if body.len() + chunk.len() > 4096 {
                return Err(AuthError::Upstream);
            }
            body.extend_from_slice(&chunk);
        }
        check_response(std::str::from_utf8(&body).map_err(|_| AuthError::Invalid)?)
    }
}

fn configured_url(raw: &str) -> Result<Url, AuthError> {
    let url = Url::parse(raw).map_err(|_| AuthError::Configuration)?;
    if url.scheme() != "https"
        || !raw.is_ascii()
        || url.as_str() != raw
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path().contains('%')
    {
        return Err(AuthError::Configuration);
    }
    Ok(url)
}

fn parse_assertion(raw: &str, state: &str) -> Result<Fields, AuthError> {
    if raw.len() > 16384
        || state.len() != 43
        || !state
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(AuthError::Invalid);
    }
    let mut fields = Fields::new();
    for (k, v) in form_urlencoded::parse(raw.as_bytes()) {
        if (k != "state" && !k.starts_with("openid."))
            || !k
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
            || v.is_empty()
            || !v.bytes().all(|c| c.is_ascii_graphic())
            || fields.insert(k.into_owned(), v.into_owned()).is_some()
        {
            return Err(AuthError::Invalid);
        }
    }
    if fields.remove("state").as_deref() != Some(state) {
        return Err(AuthError::Invalid);
    }
    Ok(fields)
}

fn nonce_time(nonce: &str) -> Result<i64, AuthError> {
    const FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";
    let ts = nonce.get(..20).ok_or(AuthError::Invalid)?;
    let date = NaiveDateTime::parse_from_str(ts, FORMAT).map_err(|_| AuthError::Invalid)?;
    if nonce.len() > 255 || date.format(FORMAT).to_string() != ts {
        return Err(AuthError::Invalid);
    }
    Ok(date.and_utc().timestamp())
}

fn fresh(issued: i64, now: i64) -> bool {
    (now - MAX_AGE..=now + 60).contains(&issued)
}

fn check_response(body: &str) -> Result<(), AuthError> {
    let mut kv = HashMap::new();
    for line in body.lines() {
        let (k, v) = line.split_once(':').ok_or(AuthError::Invalid)?;
        if k.is_empty() || kv.insert(k, v).is_some() {
            return Err(AuthError::Invalid);
        }
    }
    if kv.get("ns") != Some(&NS) || kv.get("is_valid") != Some(&"true") {
        return Err(AuthError::Invalid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Form, Router, routing::post};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const WEB: &str = "https://app.example.org";
    const STATE: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG";
    const OP: &str = "https://op.example.org/auth";
    const PREFIX: &str = "https://op.example.org/id/";
    const USER: &str = "https://op.example.org/id/789";

    fn provider() -> OpenId2 {
        OpenId2::new("legado", OP, PREFIX).unwrap()
    }

    fn assertion(op: &OpenId2) -> Fields {
        Fields::from([
            ("state".into(), STATE.into()),
            ("openid.ns".into(), NS.into()),
            ("openid.mode".into(), "id_res".into()),
            ("openid.op_endpoint".into(), op.endpoint.to_string()),
            ("openid.return_to".into(), op.callback(WEB, STATE)),
            ("openid.claimed_id".into(), USER.into()),
            ("openid.identity".into(), USER.into()),
            ("openid.assoc_handle".into(), "opaque".into()),
            ("openid.signed".into(), REQUIRED.join(",")),
            ("openid.sig".into(), STANDARD.encode([42; 32])),
            (
                "openid.response_nonce".into(),
                Utc::now().format("%Y-%m-%dT%H:%M:%SZabc").to_string(),
            ),
        ])
    }

    fn encode(fields: &Fields) -> String {
        form_urlencoded::Serializer::new(String::new())
            .extend_pairs(fields)
            .finish()
    }

    #[test]
    fn closed_namespace_and_explicit_consent() {
        for (op, prefix) in [
            ("http://op.example.org/auth", PREFIX),
            (OP, "https://other.example.org/id/"),
            (OP, "https://op.example.org/id"),
            (OP, "https://op.example.org/id/?"),
            ("https://login@op.example.org/auth", PREFIX),
        ] {
            assert!(OpenId2::new("legado", op, prefix).is_err());
        }
        assert!(OpenId2::new("../op", OP, PREFIX).is_err());
        assert!(OpenId2::new("legado", &format!("{OP}{}", "a".repeat(512)), PREFIX).is_err());
        let p = provider();
        assert_eq!(p.name(), "legado");
        assert_eq!(p.issuer(), format!("openid2:{OP}"));
        let url = Url::parse(&p.authorize(WEB, STATE)).unwrap();
        let params: HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(params["openid.ns"], NS);
        assert_eq!(params["openid.mode"], "checkid_setup");
        assert_eq!(params["openid.identity"], SELECT);
        assert_eq!(params["openid.claimed_id"], SELECT);
        assert_eq!(params["openid.realm"], format!("{WEB}/"));
        assert_eq!(
            params["openid.return_to"],
            format!("{WEB}/auth/legado/callback?state={STATE}")
        );
    }

    #[tokio::test]
    async fn invalid_envelopes_fail_before_contacting_op() {
        let p = provider();
        let fields = assertion(&p);
        let valid = encode(&fields);
        for (key, value) in [
            ("state", "other"),
            ("openid.return_to", "https://other.example.org/"),
            ("openid.mode", "cancel"),
            ("openid.ns", "other"),
            ("openid.op_endpoint", "https://other.example.org/"),
            ("openid.response_nonce", "2020-03-15T17:11:51Zold"),
            ("openid.response_nonce", "2999-03-15T17:11:51Zfuture"),
            ("openid.response_nonce", "nonce"),
            ("openid.claimed_id", "https://op.example.org/id/456"),
            (
                "openid.signed",
                "identity,claimed_id,op_endpoint,return_to,assoc_handle",
            ),
            ("openid.sig", "not-base64"),
        ] {
            let mut changed = fields.clone();
            changed.insert(key.into(), value.into());
            assert!(
                matches!(
                    p.verify(WEB, STATE, &encode(&changed)).await,
                    Err(AuthError::Invalid)
                ),
                "{key}"
            );
        }
        for claim in [
            "https://evil.example.org/id/789",
            "https://op.example.org/id/../789",
            "https://op.example.org/id/%2e",
            PREFIX,
        ] {
            let mut changed = fields.clone();
            changed.insert("openid.identity".into(), claim.into());
            changed.insert("openid.claimed_id".into(), claim.into());
            assert!(matches!(
                p.verify(WEB, STATE, &encode(&changed)).await,
                Err(AuthError::Invalid)
            ));
        }
        for suffix in ["&state=other", "&openid.identity=bad", "&unexpected=true"] {
            assert!(matches!(
                p.verify(WEB, STATE, &format!("{valid}{suffix}")).await,
                Err(AuthError::Invalid)
            ));
        }
    }

    async fn mock_provider() -> (OpenId2, tokio::net::TcpListener) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock = format!("http://{}/op", listener.local_addr().unwrap());
        let mut p = provider();
        // Somente os testes trocam o endereço após a validação HTTPS do construtor.
        p.endpoint = Url::parse(&mock).unwrap();
        p.http = Client::builder()
            .redirect(Policy::none())
            .no_proxy()
            .build()
            .unwrap();
        (p, listener)
    }

    #[tokio::test]
    async fn direct_post_rejects_denials_redirects_and_replay() {
        let (p, listener) = mock_provider().await;
        let mut fields = assertion(&p);
        let raw = encode(&fields);
        fields.remove("state");
        fields.insert("openid.mode".into(), "check_authentication".into());
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        let server = Router::new().route(
            "/op",
            post(move |Form(form): Form<Fields>| {
                let (count, expected) = (count.clone(), fields.clone());
                async move {
                    use axum::response::{IntoResponse, Redirect};
                    assert_eq!(form, expected);
                    let ns = format!("ns:{NS}\n");
                    match count.fetch_add(1, Ordering::SeqCst) {
                        0 => format!("{ns}is_valid:false\n").into_response(),
                        1 => Redirect::temporary("/op").into_response(),
                        _ => format!("{ns}is_valid:true\n").into_response(),
                    }
                }
            }),
        );
        let task = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        assert!(matches!(
            p.verify(WEB, STATE, &raw).await,
            Err(AuthError::Invalid)
        ));
        assert!(matches!(
            p.verify(WEB, STATE, &raw).await,
            Err(AuthError::Upstream)
        ));
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        let other = p.clone();
        let (a, b) = tokio::join!(p.verify(WEB, STATE, &raw), other.verify(WEB, STATE, &raw));
        let results = [a, b];
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Err(AuthError::Invalid)))
                .count(),
            1
        );
        assert_eq!(results.into_iter().flatten().collect::<Vec<_>>(), [USER]);
        task.abort();
    }

    #[tokio::test]
    async fn login_callback_session_and_single_use_flow() {
        use crate::auth::{Auth, SqliteStore};
        use axum::{
            body::{Body, to_bytes},
            http::{Request, header},
            response::Response,
        };
        use tower::ServiceExt;

        fn cookie(response: &Response, prefix: &str) -> String {
            response
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .map(|v| v.to_str().unwrap().split(';').next().unwrap())
                .find(|value| value.starts_with(prefix))
                .unwrap()
                .to_string()
        }

        let (p, listener) = mock_provider().await;
        let server = Router::new().route(
            "/op",
            post(|| async { format!("ns:{NS}\nis_valid:true\n") }),
        );
        let task = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        let mut fields = assertion(&p);
        let app = Auth::builder(WEB, [42; 32], SqliteStore::memory().unwrap())
            .openid2(p)
            .build()
            .unwrap()
            .routes();
        let start = app
            .clone()
            .oneshot(
                Request::get("/auth/legado/login")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let flow = cookie(&start, "__Host-arara_flow=");
        let url = Url::parse(start.headers()[header::LOCATION].to_str().unwrap()).unwrap();
        let args: HashMap<_, _> = url.query_pairs().collect();
        let callback = Url::parse(&args["openid.return_to"]).unwrap();
        fields.insert(
            "state".into(),
            callback.query_pairs().next().unwrap().1.into_owned(),
        );
        fields.insert("openid.return_to".into(), callback.to_string());
        let path = format!("{}?{}", callback.path(), encode(&fields));
        let call = || {
            Request::get(&path)
                .header(header::COOKIE, &flow)
                .body(Body::empty())
                .unwrap()
        };
        let issued = app.clone().oneshot(call()).await.unwrap();
        assert_eq!(issued.status(), StatusCode::SEE_OTHER);
        let sid = cookie(&issued, "__Host-arara_sid=");
        assert_eq!(
            app.clone().oneshot(call()).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        let me = app
            .oneshot(
                Request::get("/auth/me")
                    .header(header::COOKIE, &sid)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let data = to_bytes(me.into_body(), 4096).await.unwrap();
        let profile: serde_json::Value = serde_json::from_slice(&data).unwrap();
        assert_eq!(profile["provider"], "legado");
        assert_eq!(profile["providers"], serde_json::json!(["legado"]));
        assert!(!profile.to_string().contains(USER));
        task.abort();
    }

    #[test]
    fn direct_response_rejects_ambiguous_result() {
        assert!(check_response(&format!("ns:{NS}\nis_valid:true\nis_valid:false\n")).is_err());
        assert!(check_response("is_valid:true\n").is_err());
        assert!(check_response(&format!("ns:{NS}\nis_valid:trueX\n")).is_err());
    }
}
