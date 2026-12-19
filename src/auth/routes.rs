use super::*;
use axum::{
    Router,
    body::Bytes,
    extract::{Path, RawQuery, Request, State},
    http::{HeaderMap, HeaderValue, header},
    middleware::{self, Next},
    response::Redirect,
    routing::{get, post},
};
use subtle::ConstantTimeEq;

impl Auth {
    /// Rotas absolutas. Adicione com App::merge.
    pub fn routes(&self) -> Router {
        Router::new()
            .route("/auth/providers", get(providers))
            .route("/auth/me", get(me))
            .route("/auth/{name}/login", get(login))
            .route("/auth/{name}/link", post(link))
            .route("/auth/{name}/callback", get(callback))
            .route("/auth/logout", post(logout))
            .with_state(self.clone())
            .layer(middleware::from_fn(private))
    }

    /// Exige sessão. Métodos não seguros exigem também X-CSRF-Token.
    pub fn protect(&self, routes: Router) -> Router {
        self.guarded(routes, None)
    }

    /// Exige que o login da sessão tenha ocorrido via este provedor.
    /// Um vínculo, por si só, não dá acesso a rotas com esta exigência.
    pub fn require_provider(&self, provider: &str, routes: Router) -> Result<Router, AuthError> {
        if !self.0.providers.contains_key(provider) {
            return Err(AuthError::Unknown);
        }
        Ok(self.guarded(routes, Some(provider.to_owned())))
    }

    fn guarded(&self, routes: Router, required: Option<String>) -> Router {
        routes
            .layer(middleware::from_fn_with_state(
                (self.clone(), required),
                require_user,
            ))
            .layer(middleware::from_fn(private))
    }

    fn cookie_name(&self, kind: &str) -> String {
        let prefix = if self.0.origin.starts_with("https:") {
            "__Host-"
        } else {
            ""
        };
        format!("{prefix}arara_{kind}")
    }
    fn cookie(&self, h: &HeaderMap, kind: &str) -> Option<String> {
        let name = self.cookie_name(kind);
        let mut values = h
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|line| line.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .filter_map(|(k, v)| (k == name).then_some(v));
        let first = values.next()?;
        (values.next().is_none() && token_format(first)).then(|| first.to_owned())
    }
    fn set_cookie(&self, response: &mut Response, kind: &str, value: &str, seconds: u64) {
        let secure = if self.0.origin.starts_with("https:") {
            "; Secure"
        } else {
            ""
        };
        let name = self.cookie_name(kind);
        let raw =
            format!("{name}={value}; Max-Age={seconds}; Path=/; HttpOnly; SameSite=Lax{secure}");
        response.headers_mut().append(
            header::SET_COOKIE,
            HeaderValue::from_str(&raw).expect("cookie interno válido"),
        );
    }

    async fn session(&self, h: &HeaderMap) -> Result<(String, Session), AuthError> {
        let token = self.cookie(h, "sid").ok_or(AuthError::Unauthorized)?;
        let key = self.tag("sid", &token);
        let mut sessions = self.0.sessions.lock().await;
        let session = sessions.get(&key).ok_or(AuthError::Unauthorized)?;
        if session.authenticated.elapsed() >= self.0.ttl {
            sessions.remove(&key);
            return Err(AuthError::Unauthorized);
        }
        Ok((key, session.clone()))
    }

    fn check_csrf(
        &self,
        headers: &HeaderMap,
        body: &[u8],
        session: &Session,
    ) -> Result<(), AuthError> {
        if headers
            .get_all(header::ORIGIN)
            .iter()
            .any(|h| h.as_bytes() != self.0.origin.as_bytes())
        {
            return Err(AuthError::Forbidden);
        }
        let value = if let Some(v) = headers.get("x-csrf-token") {
            v.to_str().map_err(|_| AuthError::Forbidden)?.to_owned()
        } else if body.len() <= 1024
            && headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|ct| ct.split(';').next() == Some("application/x-www-form-urlencoded"))
        {
            url::form_urlencoded::parse(body)
                .find_map(|(k, v)| (k == "csrf_token").then(|| v.into_owned()))
                .ok_or(AuthError::Forbidden)?
        } else {
            return Err(AuthError::Forbidden);
        };
        if !bool::from(value.as_bytes().ct_eq(session.csrf.as_bytes())) {
            return Err(AuthError::Forbidden);
        }
        Ok(())
    }

    async fn start(&self, name: String, link: Option<String>) -> Result<Response, AuthError> {
        let provider = self.0.providers.get(&name).ok_or(AuthError::Unknown)?;
        let state = random_token();
        let browser = random_token();
        let (target, proof) = match provider {
            Backend::Oidc(p) => {
                let (url, p) = p.authorize(&state).await?;
                (url, Some(p))
            }
            #[cfg(feature = "openid2")]
            Backend::Legacy(p) => (p.authorize(&self.0.origin, &state), None),
        };
        let mut flows = self.0.flows.lock().await;
        flows.retain(|_, flow| flow.created.elapsed() < FLOW_TTL);
        if flows.len() >= MAX_PENDING {
            return Err(AuthError::Busy);
        }
        flows.insert(
            self.tag("flow", &format!("{browser}:{state}")),
            Flow {
                created: Instant::now(),
                name,
                proof,
                link,
            },
        );
        let mut response = Redirect::to(&target).into_response();
        self.set_cookie(&mut response, "flow", &browser, FLOW_TTL.as_secs());
        Ok(response)
    }
}

fn token_format(token: &str) -> bool {
    token.len() == 43
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
async fn private(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    res.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    res
}
async fn require_user(
    State((auth, required)): State<(Auth, Option<String>)>,
    mut req: Request,
    next: Next,
) -> Result<Response, AuthError> {
    let (_, s) = auth.session(req.headers()).await?;
    if required.is_some_and(|name| name != s.user.provider) {
        return Err(AuthError::Forbidden);
    }
    if !req.method().is_safe() {
        auth.check_csrf(req.headers(), &[], &s)?;
    }
    req.extensions_mut().insert(s.user);
    Ok(next.run(req).await)
}
async fn providers(State(auth): State<Auth>) -> Json<Vec<String>> {
    Json(auth.0.providers.keys().cloned().collect())
}
async fn me(
    State(auth): State<Auth>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AuthError> {
    let (_, s) = auth.session(&headers).await?;
    let issuers = auth.0.store.issuers(&s.user.user_id).await?;
    let linked: Vec<_> = auth
        .0
        .providers
        .iter()
        .filter_map(|(k, p)| issuers.iter().any(|iss| iss == p.issuer()).then_some(k))
        .collect();
    Ok(Json(
        json!({"user_id":s.user.user_id,"provider":s.user.provider,"providers":linked,"csrf_token":s.csrf}),
    ))
}

async fn login(
    State(auth): State<Auth>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Result<Response, AuthError> {
    if auth.session(&headers).await.is_ok() {
        return Err(AuthError::Active);
    }
    auth.start(name, None).await
}

async fn link(
    State(auth): State<Auth>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AuthError> {
    let (key, s) = auth.session(&headers).await?;
    auth.check_csrf(&headers, &body, &s)?;
    if s.authenticated.elapsed() > MAX_LINK_AGE {
        return Err(AuthError::Stale);
    }
    auth.start(name, Some(key)).await
}

fn parse_callback(raw: &str) -> Result<HashMap<String, String>, AuthError> {
    let mut args = HashMap::new();
    for (k, v) in url::form_urlencoded::parse(raw.as_bytes()) {
        if args.insert(k.into_owned(), v.into_owned()).is_some() {
            return Err(AuthError::Invalid);
        }
    }
    Ok(args)
}
async fn callback(
    State(auth): State<Auth>,
    Path(name): Path<String>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Result<Response, AuthError> {
    use AuthError::Invalid;
    let raw = raw.ok_or(Invalid)?;
    let mut args = parse_callback(&raw)?;
    let state = args
        .remove("state")
        .filter(|s| token_format(s))
        .ok_or(Invalid)?;
    let browser = auth.cookie(&headers, "flow").ok_or(Invalid)?;
    let handle = auth.tag("flow", &format!("{browser}:{state}"));
    // Consuma antes de qualquer I/O. O retorno não pode ser repetido nem trocado entre provedores.
    let flow = auth
        .0
        .flows
        .lock()
        .await
        .remove(&handle)
        .filter(|flow| flow.created.elapsed() < FLOW_TTL && flow.name == name)
        .ok_or(Invalid)?;
    let backend = auth.0.providers.get(&name).ok_or(Invalid)?;
    if args.contains_key("error") || args.get("iss").is_some_and(|iss| iss != backend.issuer()) {
        return Err(Invalid);
    }
    let old = auth.session(&headers).await.ok();
    if flow.link.as_ref() != old.as_ref().map(|(key, _)| key) {
        return Err(Invalid);
    }
    let (sub, end) = match backend {
        Backend::Oidc(p) => {
            let code = args
                .remove("code")
                .filter(|code| !code.is_empty())
                .ok_or(Invalid)?;
            (
                p.verify(flow.proof.ok_or(Invalid)?, code).await?,
                p.logout(&auth.0.origin),
            )
        }
        #[cfg(feature = "openid2")]
        Backend::Legacy(p) => (p.verify(&auth.0.origin, &state, &raw).await?, None),
    };
    // Serialize vínculo e logout da mesma sessão. Revise o estado após a ida ao provedor.
    let _action = if let Some((key, s)) = &old {
        let lock = s.action.lock().await;
        if s.authenticated.elapsed() > MAX_LINK_AGE || &auth.session(&headers).await?.0 != key {
            return Err(AuthError::Stale);
        }
        Some(lock)
    } else {
        None
    };
    let target = old.as_ref().map(|(_, s)| s.user.user_id.as_str());
    let issuer = backend.issuer();
    let subject_key = auth.tag(issuer, &sub);
    let user_id = auth.0.store.resolve(issuer, &subject_key, target).await?;
    let mut s = Session {
        user: User {
            user_id,
            provider: name,
        },
        csrf: random_token(),
        authenticated: Instant::now(),
        logout: end,
        action: Arc::default(),
    };
    let token = random_token();
    let mut sessions = auth.0.sessions.lock().await;
    if let Some((key, previous)) = &old {
        sessions.remove(key).ok_or(AuthError::Unauthorized)?;
        s.authenticated = previous.authenticated;
        s.user.provider.clone_from(&previous.user.provider);
        s.logout = s.logout.or_else(|| previous.logout.clone());
    }
    if sessions.len() >= MAX_SESSIONS {
        sessions.retain(|_, s| s.authenticated.elapsed() < auth.0.ttl);
        if sessions.len() >= MAX_SESSIONS {
            return Err(AuthError::Busy);
        }
    }
    let seconds = auth
        .0
        .ttl
        .as_secs()
        .checked_sub(s.authenticated.elapsed().as_secs())
        .filter(|n| *n > 0)
        .ok_or(AuthError::Unauthorized)?;
    sessions.insert(auth.tag("sid", &token), s);
    let mut response = Redirect::to("/").into_response();
    auth.set_cookie(&mut response, "flow", "", 0);
    auth.set_cookie(&mut response, "sid", &token, seconds);
    Ok(response)
}

async fn logout(
    State(auth): State<Auth>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AuthError> {
    let (key, s) = auth.session(&headers).await?;
    auth.check_csrf(&headers, &body, &s)?;
    let _action = s.action.lock().await;
    auth.0
        .sessions
        .lock()
        .await
        .remove(&key)
        .ok_or(AuthError::Unauthorized)?;
    let mut response = Redirect::to(s.logout.as_deref().unwrap_or("/")).into_response();
    auth.set_cookie(&mut response, "sid", "", 0);
    auth.set_cookie(&mut response, "flow", "", 0);
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn production_cookie_is_host_only_and_ambiguous_cookies_are_refused() {
        let auth = Auth::builder(
            "https://app.example",
            [3; 32],
            SqliteStore::memory().unwrap(),
        )
        .provider(Provider::google("id", "secret"))
        .build()
        .unwrap();
        let mut res = Redirect::to("/").into_response();
        let sid = random_token();
        auth.set_cookie(&mut res, "sid", &sid, 300);
        let value = res.headers()[header::SET_COOKIE].to_str().unwrap();
        assert_eq!(
            value,
            format!("__Host-arara_sid={sid}; Max-Age=300; Path=/; HttpOnly; SameSite=Lax; Secure")
        );
        let pair = value.split(';').next().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(pair).unwrap());
        assert_eq!(auth.cookie(&headers, "sid"), Some(sid));
        headers.append(header::COOKIE, HeaderValue::from_str(pair).unwrap());
        assert_eq!(auth.cookie(&headers, "sid"), None);
    }
}
