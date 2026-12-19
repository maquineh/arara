//! Mesma autorização para CRUD, abertura de streams e emissão de tickets.
use super::CrudService;
use crate::{
    Inject, Router,
    cache::RedisCache,
    keycloak::{Denied, Keycloak},
    orm::Database,
    rate_limit::RateLimiter,
    realtime::{EventHub, StreamScope},
    tenant::{Tenant, Tenants},
};
use axum::{
    Extension, Json,
    extract::Request,
    http::{Method, StatusCode, header},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const TTL: u64 = 30;
const CAPACITY: usize = 4096;

pub(super) struct Runtime {
    pub db: Database,
    pub auth: Option<Keycloak>,
    pub cache: Option<RedisCache>,
    pub tenants: Tenants,
    pub limiter: Option<RateLimiter>,
    pub hub: EventHub,
    pub bus: Option<crate::events::EventBus>,
    pub title: String,
    pub tickets: Tickets,
}

#[derive(Clone)]
pub(super) struct Context {
    pub cache: Option<RedisCache>,
    pub resource: String,
    pub scope: Arc<str>,
    pub topic: &'static str,
    pub tenant: Tenant,
    pub hub: EventHub,
    pub bus: Option<crate::events::EventBus>,
}

#[derive(Clone)]
struct Grant {
    tenant: Tenant,
    principal: Arc<str>,
    expires: Option<u64>,
}

struct Ticket {
    grant: Grant,
    topic: &'static str,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Tickets(Mutex<HashMap<String, Ticket>>);

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Tickets {
    fn issue(&self, grant: Grant, topic: &'static str) -> Result<(String, u64), Denied> {
        let ttl = grant
            .expires
            .map_or(TTL, |exp| TTL.min(exp.saturating_sub(now())));
        if ttl == 0 {
            return Err(Denied::Unauthorized);
        }
        let mut tickets = self.0.lock().map_err(|_| Denied::Unavailable)?;
        let at = Instant::now();
        tickets.retain(|_, ticket| ticket.deadline > at);
        if tickets.len() >= CAPACITY {
            return Err(Denied::Unavailable);
        }
        let token = format!(
            "{:032x}{:032x}",
            rand::random::<u128>(),
            rand::random::<u128>()
        );
        tickets.insert(
            token.clone(),
            Ticket {
                grant,
                topic,
                deadline: at + Duration::from_secs(ttl),
            },
        );
        Ok((token, ttl))
    }

    fn redeem(&self, raw: &str, topic: &str) -> Result<Grant, Denied> {
        let key = raw
            .strip_prefix("ticket=")
            .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or(Denied::Unauthorized)?;
        let ticket = self
            .0
            .lock()
            .map_err(|_| Denied::Unavailable)?
            .remove(key)
            .ok_or(Denied::Unauthorized)?;
        if ticket.topic != topic
            || ticket.deadline <= Instant::now()
            || ticket.grant.expires.is_some_and(|exp| exp <= now())
        {
            return Err(Denied::Unauthorized);
        }
        Ok(ticket.grant)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Data,
    Ticket,
    Stream,
}

pub(super) fn permission(method: &Method) -> Option<&'static str> {
    match *method {
        Method::GET | Method::HEAD => Some("read"),
        Method::POST | Method::PUT => Some("write"),
        Method::DELETE => Some("delete"),
        _ => None,
    }
}

impl Runtime {
    async fn grant(&self, req: &mut Request, topic: &str, kind: Kind) -> Result<Grant, Response> {
        if kind == Kind::Stream
            && let Some(query) = req.uri().query()
        {
            if req.headers().contains_key(header::AUTHORIZATION)
                || req.headers().contains_key("x-tenant-id")
            {
                return Err(Denied::Unauthorized.into_response());
            }
            return self
                .tickets
                .redeem(query, topic)
                .map_err(IntoResponse::into_response);
        }
        let action = if kind == Kind::Data {
            permission(req.method())
                .ok_or_else(|| StatusCode::METHOD_NOT_ALLOWED.into_response())?
        } else {
            "read"
        };
        let user = match &self.auth {
            Some(auth) => Some(
                auth.authorize_client(req.headers(), &format!("{topic}:{action}"))
                    .await
                    .map_err(IntoResponse::into_response)?,
            ),
            None => None,
        };
        let tenant = self
            .tenants
            .resolve(req.headers(), user.as_ref())
            .map_err(IntoResponse::into_response)?;
        let mut grant = Grant {
            tenant,
            principal: "local".into(),
            expires: None,
        };
        if let Some(user) = user {
            grant.principal = format!("{}\0{}", user.issuer, user.sub).into();
            grant.expires = Some(user.expires_at);
            req.extensions_mut().insert(user);
        }
        Ok(grant)
    }

    async fn handle(
        &self,
        mut req: Request,
        next: Next,
        topic: &'static str,
        kind: Kind,
    ) -> Response {
        let grant = match self.grant(&mut req, topic, kind).await {
            Ok(grant) => grant,
            Err(response) => return response,
        };
        #[cfg(feature = "audit")]
        let audit = req
            .extensions()
            .get::<Inject<crate::audit::AuditRequest>>()
            .cloned();
        #[cfg(feature = "audit")]
        if let Some(request) = &audit
            && request
                .identify(grant.tenant.id(), grant.tenant.schema(), &grant.principal)
                .is_err()
        {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        let namespace = grant.tenant.namespace();
        let resource = format!("{}:/{topic}", self.title);
        let quota = if let Some(limiter) = &self.limiter {
            match limiter.check(&namespace, &grant.principal, &resource).await {
                Ok(quota) => Some(quota),
                Err(err) => return err.into_response(),
            }
        } else {
            None
        };

        match kind {
            Kind::Stream => {
                req.extensions_mut()
                    .insert(StreamScope::new(grant.tenant.id(), grant.expires));
            }
            Kind::Ticket => {
                req.extensions_mut().insert(grant);
            }
            Kind::Data => {
                let service = match CrudService::new(&self.db, &grant.tenant) {
                    Ok(service) => service,
                    Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
                };
                #[cfg(feature = "outbox")]
                let service = match req.extensions().get::<Inject<crate::outbox::Dispatcher>>() {
                    Some(dispatcher) => match service.with_dispatcher(dispatcher, &grant.tenant) {
                        Ok(service) => service,
                        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
                    },
                    None => service,
                };
                #[cfg(feature = "audit")]
                let service = service.with_audit(audit);
                req.extensions_mut().insert(Inject::new(service));
                req.extensions_mut().insert(grant.tenant.clone());
                req.extensions_mut().insert(Context {
                    resource: format!("{resource}:{namespace}"),
                    cache: self.cache.clone(),
                    scope: grant.principal,
                    topic,
                    tenant: grant.tenant,
                    hub: self.hub.clone(),
                    bus: self.bus.clone(),
                });
            }
        }
        let mut response = next.run(req).await;
        if let Some(quota) = quota {
            quota.apply(response.headers_mut());
        }
        response
    }
}

pub(super) fn protect(data: Router, path: &'static str, runtime: Arc<Runtime>) -> Router {
    let topic = path.trim_start_matches('/');
    let guarded = |router: Router, kind: Kind| {
        let runtime = runtime.clone();
        router.route_layer(from_fn(move |req: Request, next: Next| {
            let runtime = runtime.clone();
            async move {
                let mut res = runtime.handle(req, next, topic, kind).await;
                res.headers_mut().insert(
                    header::CACHE_CONTROL,
                    header::HeaderValue::from_static("private, no-store"),
                );
                res
            }
        }))
    };
    let tickets = runtime.clone();
    let issue = post(move |Extension(grant): Extension<Grant>| async move {
        match tickets.tickets.issue(grant, topic) {
            Ok((token, ttl)) => Json(json!({"ticket":token,"expires_in":ttl})).into_response(),
            Err(Denied::Unavailable) => (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"erro":"capacidade de tickets esgotada"})),
            )
                .into_response(),
            Err(err) => err.into_response(),
        }
    });
    let ticket = Router::new().route(&format!("{path}/stream-ticket"), issue);
    guarded(data, Kind::Data)
        .merge(guarded(ticket, Kind::Ticket))
        .nest(path, guarded(runtime.hub.router(topic), Kind::Stream))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tickets_are_single_use_bound_to_the_topic_and_never_outlive_jwt() {
        let store = Tickets::default();
        let grant = Grant {
            tenant: Tenant::single(),
            principal: "id".into(),
            expires: Some(now() + 10),
        };
        let (key, ttl) = store.issue(grant.clone(), "orders").unwrap();
        assert!(ttl <= 10);
        let query = format!("ticket={key}");
        assert!(store.redeem(&query, "orders").is_ok());
        assert!(store.redeem(&query, "orders").is_err());
        let (key, _) = store.issue(grant.clone(), "orders").unwrap();
        assert!(store.redeem(&format!("ticket={key}"), "users").is_err());
        assert!(
            store
                .issue(
                    Grant {
                        expires: Some(now()),
                        ..grant
                    },
                    "orders"
                )
                .is_err()
        );
    }
}
