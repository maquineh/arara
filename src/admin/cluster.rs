//! Registro de presença por processo. Somente contadores HTTP e rótulos de
//! operação vão ao Redis. O relógio do servidor decide a validade das amostras.
use super::{Admin, Observability};
use crate::cache::RedisCache;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    runtime::Handle,
    sync::watch,
    time::{sleep, timeout},
};

const PERIOD: Duration = Duration::from_secs(5);
const STALE_SECS: u64 = 15;
const TTL: u64 = 30;
const LIMIT: usize = 256;
const BUDGET: Duration = Duration::from_millis(750);

// ZSET de presença e HASH com as amostras no mesmo slot. A chave aleatória
// identifica um processo por implantação, inclusive ao reutilizar um nome.
// O índice é limitado e nenhuma consulta percorre a base do Redis.
const UPDATE: &str = r#"
local now = tonumber(redis.call('TIME')[1])
local index, samples = KEYS[1], KEYS[2]
local ttl, limit = tonumber(ARGV[1]), tonumber(ARGV[2])
if redis.call('EXISTS', index) == 0 then redis.call('DEL', samples) end
local expired = redis.call('ZRANGEBYSCORE',index,'-inf',now-ttl,'LIMIT',0,limit)
for _,key in ipairs(expired) do
  redis.call('HDEL',samples,key)
  redis.call('ZREM',index,key)
end
if not redis.call('ZSCORE',index,ARGV[3]) and redis.call('ZCARD',index) >= limit then
  return 0
end
redis.call('ZADD',index,now,ARGV[3])
redis.call('HSET',samples,ARGV[3],ARGV[4])
redis.call('EXPIRE',index,ttl)
redis.call('EXPIRE',samples,ttl)
return 1
"#;

const READ: &str = r#"
local now = tonumber(redis.call('TIME')[1])
local members = redis.call('ZREVRANGEBYSCORE',KEYS[1],now,now-tonumber(ARGV[1])+1,
                            'WITHSCORES','LIMIT',0,tonumber(ARGV[2]))
local result = {}
for i=1,#members,2 do
  local sample = redis.call('HGET',KEYS[2],members[i])
  if sample and #sample <= 2048 then
    table.insert(result,{members[i],now-tonumber(members[i+1]),sample})
  end
end
return result
"#;

#[derive(Debug, thiserror::Error)]
pub enum ClusterError {
    #[error("ARARA_ADMIN_CLUSTER deve ser 0 ou 1")]
    Flag,
    #[error("informe ARARA_REDIS_URL e um prefixo válido para o Admin")]
    Redis,
    #[error("identificador da instância inválido")]
    Id,
    #[error("inicie o painel multi-instância dentro do runtime Tokio")]
    Runtime,
}

#[derive(Clone)]
pub(super) struct Cluster {
    membership: Arc<Membership>,
    // Ao descartar o último router, o publicador deixa de renovar a presença.
    _life: watch::Sender<()>,
}

struct Membership {
    redis: RedisCache,
    key: String,
    session: String,
    id: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    id: String,
    version: String,
    uptime: u64,
    requests: u64,
    errors: u64,
    in_flight: u64,
    avg_ms: f64,
    history: Vec<u64>,
}

#[derive(Serialize)]
struct Instance {
    #[serde(flatten)]
    sample: Sample,
    local: bool,
    status: &'static str,
    age: u64,
}

fn valid_label(label: &str) -> bool {
    (1..=128).contains(&label.len())
        && label
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
}

fn setting(name: &str, error: ClusterError) -> Result<Option<String>, ClusterError> {
    env::var_os(name)
        .map(|raw| raw.into_string().map_err(|_| error))
        .transpose()
}

impl Admin {
    /// Ativa a publicação com ARARA_ADMIN_CLUSTER=1 e ARARA_REDIS_URL.
    /// ARARA_ADMIN_CLUSTER_PREFIX e ARARA_INSTANCE_ID são opcionais.
    pub fn cluster_from_env(self) -> Result<Self, ClusterError> {
        match setting("ARARA_ADMIN_CLUSTER", ClusterError::Flag)?.as_deref() {
            None | Some("0") => Ok(self),
            Some("1") => {
                let url = env::var("ARARA_REDIS_URL").map_err(|_| ClusterError::Redis)?;
                let prefix = setting("ARARA_ADMIN_CLUSTER_PREFIX", ClusterError::Redis)?;
                let id = setting("ARARA_INSTANCE_ID", ClusterError::Id)?;
                self.cluster(&url, prefix.as_deref().unwrap_or("arara"), id.as_deref())
            }
            _ => Err(ClusterError::Flag),
        }
    }

    /// Publica os contadores locais no grupo formado por prefixo e nome da aplicação.
    /// Use um prefixo distinto por ambiente e identificadores sem segredos.
    pub fn cluster(
        mut self,
        url: &str,
        prefix: &str,
        id: Option<&str>,
    ) -> Result<Self, ClusterError> {
        let redis = RedisCache::new(url, prefix, TTL).map_err(|_| ClusterError::Redis)?;
        let session = format!("{:032x}", rand::random::<u128>());
        let id = id
            .map(str::to_owned)
            .unwrap_or_else(|| format!("api-{}", &session[..12]));
        if !valid_label(&id) {
            return Err(ClusterError::Id);
        }
        let runtime = Handle::try_current().map_err(|_| ClusterError::Runtime)?;
        let digest = Sha256::digest(self.name.as_bytes());
        let key = format!("{prefix}:admin:v1:{{{digest:x}}}");
        let membership = Arc::new(Membership {
            redis,
            key,
            session,
            id,
        });
        let (_life, receiver) = watch::channel(());
        runtime.spawn(
            membership
                .clone()
                .run(self.metrics.clone(), self.started, receiver),
        );
        self.cluster = Some(Cluster { membership, _life });
        Ok(self)
    }
}

impl Membership {
    fn script(&self, code: &str) -> redis::Cmd {
        let mut cmd = redis::cmd("EVAL");
        cmd.arg(code)
            .arg(2)
            .arg(format!("{}:members", self.key))
            .arg(format!("{}:samples", self.key))
            .arg(TTL)
            .arg(LIMIT);
        cmd
    }

    async fn publish(&self, metrics: &Observability, started: Instant) -> Result<(), ()> {
        let mut redis = self.redis.connection().await.map_err(|_| ())?;
        let http = metrics.snapshot();
        let sample = Sample {
            id: self.id.clone(),
            version: env!("CARGO_PKG_VERSION").into(),
            uptime: started.elapsed().as_secs(),
            requests: http.requests,
            errors: http.errors,
            in_flight: http.in_flight,
            avg_ms: http.avg_ms,
            history: http.history,
        };
        let data = serde_json::to_string(&sample).map_err(|_| ())?;
        let updated = self
            .script(UPDATE)
            .arg(&self.session)
            .arg(data)
            .query_async::<i64>(&mut redis)
            .await
            .map_err(|_| ())?;
        if updated == 1 { Ok(()) } else { Err(()) }
    }

    async fn run(
        self: Arc<Self>,
        metrics: Observability,
        started: Instant,
        mut life: watch::Receiver<()>,
    ) {
        let mut warned = false;
        loop {
            let failed = !matches!(
                timeout(BUDGET, self.publish(&metrics, started)).await,
                Ok(Ok(()))
            );
            if failed && !warned {
                tracing::warn!(
                    "não foi possível publicar no Admin. Verifique o Redis e o limite de instâncias"
                );
            }
            warned = failed;
            tokio::select! {
                _ = life.changed() => break,
                _ = sleep(PERIOD) => (),
            }
        }
    }

    async fn read(&self) -> Result<Value, ()> {
        let mut redis = self.redis.connection().await.map_err(|_| ())?;
        let rows: Vec<(String, u64, String)> = self
            .script(READ)
            .query_async(&mut redis)
            .await
            .map_err(|_| ())?;
        let mut instances = Vec::with_capacity(rows.len());
        for (session, age, payload) in rows {
            let Ok(sample) = serde_json::from_str::<Sample>(&payload) else {
                continue;
            };
            if !valid_label(&sample.id)
                || !valid_label(&sample.version)
                || sample.history.len() > 60
                || sample.errors > sample.requests
                || !(0.0..=u32::MAX as f64).contains(&sample.avg_ms)
            {
                continue;
            }
            instances.push(Instance {
                sample,
                age,
                local: session == self.session,
                status: if age < STALE_SECS { "active" } else { "stale" },
            });
        }
        Ok(summary(&self.id, instances))
    }
}

fn summary(id: &str, mut instances: Vec<Instance>) -> Value {
    instances.sort_by(|a, b| a.sample.id.cmp(&b.sample.id));
    let mut requests = 0u64;
    let mut errors = 0u64;
    let mut in_flight = 0u64;
    let mut elapsed = 0.0;
    let mut active = 0;
    for node in instances.iter().filter(|i| i.status == "active") {
        active += 1;
        requests = requests.saturating_add(node.sample.requests);
        errors = errors.saturating_add(node.sample.errors);
        in_flight = in_flight.saturating_add(node.sample.in_flight);
        elapsed += node.sample.avg_ms * node.sample.requests as f64;
    }
    json!({
        "id": id, "active": active, "stale": instances.len()-active,
        "requests": requests, "errors": errors, "in_flight": in_flight,
        "avg_ms": elapsed / (requests.max(1) as f64), "instances": instances,
        "ttl": TTL, "stale_after": STALE_SECS, "limit": LIMIT
    })
}

impl Cluster {
    pub(super) async fn snapshot(&self) -> Value {
        match timeout(BUDGET, self.membership.read()).await {
            Ok(Ok(value)) => value,
            _ => json!({"id":self.membership.id, "unavailable":true}),
        }
    }
}
