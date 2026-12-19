//! Limite distribuído por janela fixa no Redis.
//!
//! Use apenas identidades já verificadas. Este exemplo lê uma extensão inserida
//! pelo filtro de autenticação da aplicação, antes desta camada.
//!
//! ```no_run
//! use arara::{App, IntoResponse, axum::http::StatusCode, rate_limit::RateLimiter};
//!
//! #[derive(Clone)]
//! struct Identity { tenant: String, subject: String }
//!
//! fn reports(app: App, limiter: RateLimiter) -> App {
//!     app.middleware(move |request, next| {
//!         let limiter = limiter.clone();
//!         async move {
//!             let Some(id) = request.extensions().get::<Identity>().cloned() else {
//!                 return StatusCode::UNAUTHORIZED.into_response();
//!             };
//!             match limiter.check(&id.tenant, &id.subject, "relatorios").await {
//!                 Ok(quota) => {
//!                     let mut response = next.run(request).await;
//!                     quota.apply(response.headers_mut());
//!                     response
//!                 }
//!                 Err(error) => error.into_response(),
//!             }
//!         }
//!     }).get("/relatorios", || async { "ok" })
//! }
//! ```

use crate::cache::RedisCache;
use axum::{
    Json,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};
use std::{env, sync::Arc, time::Duration};
use tokio::time::timeout;

// KEYS[1] identifica uma cota. ARGV contém limite e duração em segundos.
// O primeiro SET já cria o prazo. INCR o preserva. Requisições excedentes
// não estendem o prazo nem aumentam indefinidamente o contador.
const WINDOW: &str = r#"
local limit = tonumber(ARGV[1])
local n = redis.call('GET', KEYS[1])
if not n then
    redis.call('SET', KEYS[1], 1, 'EX', ARGV[2])
    n = 1
elseif tonumber(n) < limit then
    n = redis.call('INCR', KEYS[1])
else
    n = limit + 1
end
local ms = redis.call('PTTL', KEYS[1])
local now = redis.call('TIME')
local reset = tonumber(now[1]) + math.ceil((tonumber(now[2]) + ms * 1000) / 1000000)
return {n, ms, reset}
"#;

/// Compartilhe um limitador por política. Mantenha a mesma configuração em cada réplica.
#[derive(Clone)]
pub struct RateLimiter {
    redis: RedisCache,
    prefix: Arc<str>,
    limit: u32,
    seconds: u64,
}

/// O diagnóstico identifica a opção inválida sem incluir valores do ambiente.
#[derive(Debug, thiserror::Error)]
#[error("configuração inválida ou ausente em {0}")]
pub struct ConfigError(&'static str);

/// Estado da janela segundo o relógio do servidor Redis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quota {
    pub limit: u32,
    pub remaining: u32,
    /// Instante de renovação, em segundos Unix arredondados para cima.
    pub reset_at: u64,
}

impl Quota {
    /// Acrescenta os três cabeçalhos `X-RateLimit-*` à resposta da aplicação.
    pub fn apply(&self, headers: &mut HeaderMap) {
        headers.insert("x-ratelimit-limit", self.limit.into());
        headers.insert("x-ratelimit-remaining", self.remaining.into());
        headers.insert("x-ratelimit-reset", self.reset_at.into());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Denied {
    /// HTTP 429. O prazo de nova tentativa é expresso em segundos.
    #[error("limite de requisições excedido")]
    Exceeded { quota: Quota, retry_after: u64 },
    /// HTTP 503. A cota não pôde ser verificada.
    #[error("controle de requisições indisponível")]
    Unavailable,
}

impl IntoResponse for Denied {
    fn into_response(self) -> Response {
        let code = match self {
            Self::Exceeded { .. } => StatusCode::TOO_MANY_REQUESTS,
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        };
        let mut response = (
            code,
            [(header::CACHE_CONTROL, "no-store")],
            Json(serde_json::json!({"erro": self.to_string()})),
        )
            .into_response();
        if let Self::Exceeded { quota, retry_after } = self {
            quota.apply(response.headers_mut());
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, retry_after.into());
        }
        response
    }
}

fn setting(name: &'static str) -> Result<Option<String>, ConfigError> {
    env::var_os(name)
        .map(|value| value.into_string().map_err(|_| ConfigError(name)))
        .transpose()
}

impl RateLimiter {
    /// Sem ARARA_RATE_LIMIT, retorna Ok(None). Se ativado, requer ARARA_REDIS_URL.
    pub fn from_env() -> Result<Option<Self>, ConfigError> {
        let Some(value) = setting("ARARA_RATE_LIMIT")? else {
            return Ok(None);
        };
        let limit = value.parse().map_err(|_| ConfigError("ARARA_RATE_LIMIT"))?;
        let seconds = setting("ARARA_RATE_WINDOW_SECONDS")?
            .map(|s| {
                s.parse()
                    .map_err(|_| ConfigError("ARARA_RATE_WINDOW_SECONDS"))
            })
            .transpose()?
            .unwrap_or(60);
        let url = setting("ARARA_REDIS_URL")?.ok_or(ConfigError("ARARA_REDIS_URL"))?;
        let prefix = setting("ARARA_REDIS_PREFIX")?.unwrap_or_else(|| "arara".into());
        Self::new(&url, &prefix, limit, seconds).map(Some)
    }

    /// Limite positivo, janela de 1 a 86400 segundos e prefixo comum às réplicas.
    pub fn new(url: &str, prefix: &str, limit: u32, seconds: u64) -> Result<Self, ConfigError> {
        if limit == 0 {
            return Err(ConfigError("ARARA_RATE_LIMIT"));
        }
        if !(1..=86_400).contains(&seconds) {
            return Err(ConfigError("ARARA_RATE_WINDOW_SECONDS"));
        }
        let redis = RedisCache::new(url, prefix, seconds)
            .map_err(|_| ConfigError("ARARA_REDIS_URL ou ARARA_REDIS_PREFIX"))?;
        Ok(Self {
            redis,
            prefix: prefix.into(),
            limit,
            seconds,
        })
    }

    fn key(&self, tenant: &str, principal: &str, resource: &str) -> String {
        let mut hash = Sha256::new();
        for value in [tenant, principal, resource] {
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value.as_bytes());
        }
        format!("{}:rate:v1:{:x}", self.prefix, hash.finalize())
    }

    /// Consome uma unidade antes de executar o handler. Use um nome estável
    /// de recurso, sem ID de registro, filtros ou parâmetros da URL.
    pub async fn check(
        &self,
        tenant: &str,
        principal: &str,
        resource: &str,
    ) -> Result<Quota, Denied> {
        let key = self.key(tenant, principal, resource);
        let (count, ttl_ms, reset_at) = timeout(Duration::from_millis(500), async {
            let mut conn = self
                .redis
                .connection()
                .await
                .map_err(|_| Denied::Unavailable)?;
            redis::cmd("EVAL")
                .arg(WINDOW)
                .arg(1)
                .arg(key)
                .arg(self.limit)
                .arg(self.seconds)
                .query_async::<(i64, i64, u64)>(&mut conn)
                .await
                .map_err(|_| Denied::Unavailable)
        })
        .await
        .map_err(|_| Denied::Unavailable)??;
        if count < 1 || ttl_ms < 0 {
            return Err(Denied::Unavailable);
        }
        let quota = Quota {
            limit: self.limit,
            remaining: (i64::from(self.limit) - count).max(0) as u32,
            reset_at,
        };
        if count > i64::from(self.limit) {
            return Err(Denied::Exceeded {
                quota,
                retry_after: (ttl_ms as u64).div_ceil(1000).max(1),
            });
        }
        Ok(quota)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_policy_and_masks_config() {
        let url = "redis://127.0.0.1/";
        for (limit, seconds) in [(0, 30), (1, 0), (1, 86_401)] {
            assert!(RateLimiter::new(url, "teste", limit, seconds).is_err());
        }
        assert!(RateLimiter::new(url, "teste", u32::MAX, 86_400).is_ok());
        assert!(RateLimiter::new(url, "x*", 1, 5).is_err());
        let err = RateLimiter::new("http://demo:segredo@invalid/", "teste", 1, 1)
            .err()
            .unwrap();
        assert!(!format!("{err:?} {err}").contains("segredo"));
    }

    #[test]
    fn key_uses_length_delimited_identity_and_resource() {
        let limiter = RateLimiter::new("redis://127.0.0.1/", "app", 2, 30).unwrap();
        let key = limiter.key("a", "b:alice", "produtos");
        assert!(key.starts_with("app:rate:v1:"));
        assert!(!key.contains("alice") && !key.contains("produtos"));
        assert_ne!(key, limiter.key("a:b", "alice", "produtos"));
        assert_ne!(key, limiter.key("a", "b:alice", "pedidos"));
    }

    #[test]
    fn rejection_includes_quota_and_retry_delay() {
        let quota = Quota {
            limit: 8,
            remaining: 0,
            reset_at: 1234,
        };
        let response = Denied::Exceeded {
            quota,
            retry_after: 12,
        }
        .into_response();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        let headers = response.headers();
        assert_eq!(headers[header::RETRY_AFTER], "12");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(headers["x-ratelimit-limit"], "8");
        assert_eq!(headers["x-ratelimit-remaining"], "0");
        assert_eq!(headers["x-ratelimit-reset"], "1234");
    }

    #[tokio::test]
    async fn timeout_denies_access_without_an_invented_quota() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("redis://{}/", listener.local_addr().unwrap());
        let limiter = RateLimiter::new(&url, "teste", 3, 10).unwrap();
        let error = timeout(Duration::from_secs(2), limiter.check("org", "user", "api"))
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(error, Denied::Unavailable);
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(!response.headers().contains_key("x-ratelimit-remaining"));
    }

    #[tokio::test]
    #[ignore = "requer ARARA_REDIS_TEST_URL em uma instância descartável"]
    async fn redis_live_distributed_limit_is_atomic_isolated_and_expires() {
        let url = env::var("ARARA_REDIS_TEST_URL").unwrap();
        let prefix = format!("rate-test-{:032x}", rand::random::<u128>());
        let a = RateLimiter::new(&url, &prefix, 8, 30).unwrap();
        let b = RateLimiter::new(&url, &prefix, 8, 30).unwrap();
        let mut calls = tokio::task::JoinSet::new();
        for index in 0..64 {
            let node = if index % 2 == 0 { a.clone() } else { b.clone() };
            calls.spawn(async move { node.check("acme", "a", "produtos").await });
        }
        let mut remaining = Vec::new();
        while let Some(result) = calls.join_next().await {
            match result.unwrap() {
                Ok(q) => remaining.push(q.remaining),
                Err(Denied::Exceeded { quota, retry_after }) => {
                    assert_eq!(quota.remaining, 0);
                    assert!((1..=30).contains(&retry_after));
                }
                Err(Denied::Unavailable) => panic!("falha no Redis"),
            }
        }
        remaining.sort_unstable();
        assert_eq!(remaining, (0..8).collect::<Vec<_>>());
        assert_eq!(
            b.check("bravo", "a", "produtos").await.unwrap().remaining,
            7
        );
        assert_eq!(a.check("acme", "b", "produtos").await.unwrap().remaining, 7);
        assert_eq!(b.check("acme", "a", "pedidos").await.unwrap().remaining, 7);

        let short = RateLimiter::new(&url, &prefix, 1, 1).unwrap();
        let quota = short.check("acme", "a", "curto").await.unwrap();
        assert_eq!(quota.remaining, 0);
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(matches!(
            short.check("acme", "a", "curto").await,
            Err(Denied::Exceeded { retry_after: 1, .. })
        ));
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert!(short.check("acme", "a", "curto").await.is_ok());
    }
}
