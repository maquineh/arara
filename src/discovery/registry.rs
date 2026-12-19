//! Um conjunto ordenado por prefixo, com o relógio e a decisão no Redis.
use super::{Error, Result, Services, insert};
use crate::cache::RedisCache;
use std::time::Duration;
use tokio::{
    task::JoinHandle,
    time::{sleep, timeout},
};

const BUDGET: Duration = Duration::from_millis(500);

// Cada registro tem um nonce independente. Duas réplicas que anunciam a
// mesma origem podem renovar ou sair sem remover o registro uma da outra.
// O conjunto é limitado para evitar uma leitura ilimitada pelo painel.
const SCRIPT: &str = r#"
redis.replicate_commands()
local key = KEYS[1]
local action, member, ttl = ARGV[1], ARGV[2], tonumber(ARGV[3])
local t = redis.call('TIME')
local ms = t[1] * 1000 + math.floor(t[2] / 1000)
redis.call('ZREMRANGEBYSCORE', key, '-inf', ms)
if action == 'list' then
    return redis.call('ZRANGE', key, 0, 1023)
elseif action == 'remove' then
    return redis.call('ZREM', key, member)
end
if not redis.call('ZSCORE', key, member) then
    if action == 'renew' then return 0 end
    if redis.call('ZCARD', key) >= 1024 then return -1 end
end
redis.call('ZADD', key, ms + ttl * 1000, member)
local last = redis.call('ZRANGE', key, -1, -1, 'WITHSCORES')
redis.call('PEXPIREAT', key, last[2])
return 1
"#;

#[derive(Clone)]
pub(super) struct Registry {
    redis: RedisCache,
    key: String,
}

impl Registry {
    pub(super) fn new(url: &str, prefix: &str) -> Result<Self> {
        Ok(Self {
            redis: RedisCache::new(url, prefix, 1).map_err(|_| Error::Configuration)?,
            key: format!("{prefix}:discovery:v1"),
        })
    }

    async fn execute<T: redis::FromRedisValue>(
        &self,
        action: &str,
        member: &str,
        ttl: u64,
    ) -> Result<T> {
        timeout(BUDGET, async {
            let mut conn = self.redis.connection().await.map_err(|_| Error::Registry)?;
            redis::cmd("EVAL")
                .arg(SCRIPT)
                .arg(1)
                .arg(&self.key)
                .arg(action)
                .arg(member)
                .arg(ttl)
                .query_async(&mut conn)
                .await
                .map_err(|_| Error::Registry)
        })
        .await
        .map_err(|_| Error::Registry)?
    }

    pub(super) async fn list(&self, entries: &mut Services) -> Result<()> {
        let rows: Vec<String> = self.execute("list", "", 0).await?;
        for row in rows {
            let mut fields = row.split('\t');
            let (Some(name), Some(origin), Some(nonce), None) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return Err(Error::Registry);
            };
            if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::Registry);
            }
            insert(entries, name, origin).map_err(|_| Error::Registry)?;
        }
        Ok(())
    }

    pub(super) async fn register(&self, name: &str, origin: &url::Url, ttl: u64) -> Result<Lease> {
        if !(1..=3600).contains(&ttl) {
            return Err(Error::Configuration);
        }
        let lease = Lease {
            registry: self.clone(),
            member: format!("{name}\t{origin}\t{:032x}", rand::random::<u128>()),
            ttl,
        };
        lease.update("register").await?;
        Ok(lease)
    }
}

/// Inscrição manual. A expiração é calculada pelo relógio do Redis.
#[must_use = "guarde o lease para renovação ou remoção"]
pub struct Lease {
    registry: Registry,
    member: String,
    ttl: u64,
}

impl Lease {
    async fn update(&self, action: &str) -> Result<()> {
        match self
            .registry
            .execute::<i64>(action, &self.member, self.ttl)
            .await?
        {
            -1 => Err(Error::Capacity),
            0 if action == "renew" => Err(Error::Expired),
            _ => Ok(()),
        }
    }

    pub async fn renew(&self) -> Result<()> {
        self.update("renew").await
    }

    pub async fn remove(self) -> Result<()> {
        self.update("remove").await
    }

    /// Renova a cada terço do TTL e restabelece o registro após indisponibilidade.
    pub fn heartbeat(self) -> Registration {
        let lease = Self {
            registry: self.registry.clone(),
            member: self.member.clone(),
            ttl: self.ttl,
        };
        let worker = tokio::spawn(async move {
            loop {
                sleep(Duration::from_secs(lease.ttl) / 3).await;
                if let Err(error) = lease.update("register").await {
                    tracing::warn!(%error, "falha ao renovar serviço");
                }
            }
        });
        Registration {
            worker,
            lease: self,
        }
    }
}

/// Mantenha enquanto o serviço estiver ativo. Drop para as renovações.
/// Para remover imediatamente, aguarde [Registration::shutdown].
#[must_use = "o heartbeat para ao descartar Registration"]
pub struct Registration {
    worker: JoinHandle<()>,
    lease: Lease,
}

impl Registration {
    pub async fn shutdown(mut self) -> Result<()> {
        self.worker.abort();
        let _ = (&mut self.worker).await;
        self.lease.update("remove").await
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.worker.abort();
    }
}
