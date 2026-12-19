//! Cache JSON opcional em Redis. Autorize o pedido antes de consultar o cache.
//!
//! Cada escrita no banco deve chamar [`RedisCache::invalidate`] após o commit.
//! Uma leitura iniciada antes da invalidação só consegue preencher a geração antiga.

use std::{
    collections::HashMap,
    env,
    sync::{Arc, Mutex},
    time::Duration,
};

use redis::{
    Client,
    aio::{ConnectionManager, ConnectionManagerConfig},
    cmd,
};
// Habilita um provedor TLS também com --no-default-features --features redis.
use rustls as _;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::{sync::OnceCell, time::timeout};

const BUDGET: Duration = Duration::from_millis(500);
const MAX_TTL: u64 = 86_400;
const MAX_BYTES: usize = 2 * 1024 * 1024;

/// Não carrega a URL, mensagens do servidor, nomes das chaves ou dados da aplicação.
#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error("configuração inválida de Redis")]
    Configuration,
    #[error("cache Redis indisponível")]
    Unavailable,
    #[error("valor JSON inválido ou maior que 2 MiB")]
    Payload,
    #[error("ticket emitido por outro cache")]
    ForeignTicket,
}

impl From<redis::RedisError> for CacheError {
    fn from(_: redis::RedisError) -> Self {
        Self::Unavailable
    }
}

type Result<T> = std::result::Result<T, CacheError>;

/// Compartilhe os clones entre as requisições. A conexão é multiplexada e sob demanda.
#[derive(Clone)]
pub struct RedisCache(Arc<Backend>);

struct Backend {
    client: Client,
    connection: OnceCell<ConnectionManager>,
    prefix: String,
    ttl: u64,
    // Recursos estáticos em que a última invalidação local ainda não foi confirmada.
    pending: Mutex<HashMap<String, u128>>,
}

/// Resultado de uma leitura com a geração observada antes da consulta ao banco.
pub enum Lookup {
    Hit(Value),
    Miss(Ticket),
}

/// Válido somente no cache que o emitiu, incluindo os seus clones.
pub struct Ticket {
    owner: Arc<Backend>,
    key: String,
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn data_key(version: &str, generation: &str, scope: &str, key: &str) -> String {
    format!(
        "{version}:{generation}:{}:{}",
        digest(scope.as_bytes()),
        digest(key.as_bytes())
    )
}

fn setting(name: &str) -> Result<Option<String>> {
    env::var_os(name)
        .map(|s| s.into_string().map_err(|_| CacheError::Configuration))
        .transpose()
}

impl RedisCache {
    /// Sem ARARA_REDIS_URL, retorna Ok(None). Prefixo padrão arara e TTL de 60 s.
    pub async fn from_env() -> Result<Option<Self>> {
        let Some(url) = setting("ARARA_REDIS_URL")? else {
            return Ok(None);
        };
        let prefix = setting("ARARA_REDIS_PREFIX")?.unwrap_or_else(|| "arara".into());
        let ttl = setting("ARARA_REDIS_TTL_SECONDS")?
            .map(|s| s.parse().map_err(|_| CacheError::Configuration))
            .transpose()?
            .unwrap_or(60);
        Self::new(&url, &prefix, ttl).map(Some)
    }

    /// Aceita redis:// ou rediss://, prefixo ASCII de 1 a 64 bytes e TTL de 1 a 86400 s.
    /// Valida a configuração sem precisar acessar a rede na inicialização da aplicação.
    pub fn new(url: &str, prefix: &str, ttl_seconds: u64) -> Result<Self> {
        let parsed = url::Url::parse(url).map_err(|_| CacheError::Configuration)?;
        if !matches!(parsed.scheme(), "redis" | "rediss")
            || parsed.host().is_none()
            || parsed.fragment().is_some()
            || !(1..=64).contains(&prefix.len())
            || !prefix
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".:_-".contains(&c))
            || !(1..=MAX_TTL).contains(&ttl_seconds)
        {
            return Err(CacheError::Configuration);
        }
        let client = Client::open(url).map_err(|_| CacheError::Configuration)?;
        Ok(Self(Arc::new(Backend {
            client,
            connection: OnceCell::new(),
            prefix: prefix.to_owned(),
            ttl: ttl_seconds,
            pending: Mutex::default(),
        })))
    }

    pub(crate) async fn connection(&self) -> Result<ConnectionManager> {
        let manager = self
            .0
            .connection
            .get_or_try_init(|| async {
                let config = ConnectionManagerConfig::new()
                    .set_number_of_retries(0)
                    .set_connection_timeout(BUDGET)
                    .set_response_timeout(BUDGET);
                ConnectionManager::new_with_config(self.0.client.clone(), config).await
            })
            .await?;
        Ok(manager.clone())
    }

    fn version(&self, resource: &str) -> String {
        format!("{}:v1:{{{}}}", self.0.prefix, digest(resource.as_bytes()))
    }

    /// Use um recurso fixo, um escopo de autorização e uma chave com todos os filtros.
    /// Exemplo de chave de lista: `page=2&per_page=20`.
    pub async fn lookup(&self, resource: &str, scope: &str, key: &str) -> Result<Lookup> {
        timeout(BUDGET, self.read(&self.version(resource), scope, key))
            .await
            .map_err(|_| CacheError::Unavailable)?
    }

    async fn read(&self, version: &str, scope: &str, key: &str) -> Result<Lookup> {
        let mut conn = self.connection().await?;
        let pending = self.0.pending.lock().unwrap().contains_key(version);
        if pending {
            self.rotate(version, &mut conn).await?;
        }
        let current: Option<String> = cmd("GET").arg(version).query_async(&mut conn).await?;
        let generation = match current {
            Some(id) => id,
            None => {
                // A expiração ou expulsão só da versão não pode ressuscitar dados antigos.
                let id = format!("{:032x}", rand::random::<u128>());
                let created: Option<String> = cmd("SET")
                    .arg(version)
                    .arg(&id)
                    .arg("EX")
                    .arg(MAX_TTL)
                    .arg("NX")
                    .query_async(&mut conn)
                    .await?;
                if created.is_some() {
                    id
                } else {
                    cmd("GET").arg(version).query_async(&mut conn).await?
                }
            }
        };
        let entry = data_key(version, &generation, scope, key);
        // Valida a versão na mesma operação que lê a resposta.
        let (observed, body): (Option<String>, Option<Vec<u8>>) = cmd("MGET")
            .arg(version)
            .arg(&entry)
            .query_async(&mut conn)
            .await?;
        if observed.as_ref() != Some(&generation) {
            return Err(CacheError::Unavailable);
        }
        match body {
            Some(bytes) if bytes.len() <= MAX_BYTES => serde_json::from_slice(&bytes)
                .map(Lookup::Hit)
                .map_err(|_| CacheError::Payload),
            Some(_) => Err(CacheError::Payload),
            None => Ok(Lookup::Miss(Ticket {
                owner: self.0.clone(),
                key: entry,
            })),
        }
    }

    /// Grave apenas respostas bem-sucedidas. Um ticket antigo jamais escreve na nova geração.
    pub async fn store(&self, ticket: Ticket, value: &Value) -> Result<()> {
        if !Arc::ptr_eq(&ticket.owner, &self.0) {
            return Err(CacheError::ForeignTicket);
        }
        let data = serde_json::to_vec(value).map_err(|_| CacheError::Payload)?;
        if data.len() > MAX_BYTES {
            return Err(CacheError::Payload);
        }
        timeout(BUDGET, async {
            let mut conn = self.connection().await?;
            cmd("SET")
                .arg(ticket.key)
                .arg(data)
                .arg("EX")
                .arg(self.0.ttl)
                .query_async::<()>(&mut conn)
                .await?;
            Ok(())
        })
        .await
        .map_err(|_| CacheError::Unavailable)?
    }

    /// Invalida todas as páginas, itens e escopos do recurso, sem varrer o banco Redis.
    /// Após falha, o próximo lookup nesta instância tentará invalidar antes de ler.
    pub async fn invalidate(&self, resource: &str) -> Result<()> {
        let version = self.version(resource);
        let id = self.mark_pending(&version);
        timeout(BUDGET, async {
            let mut conn = self.connection().await?;
            self.confirm(&version, id, &mut conn).await
        })
        .await
        .map_err(|_| CacheError::Unavailable)?
    }

    fn mark_pending(&self, version: &str) -> u128 {
        let id = rand::random::<u128>();
        self.0
            .pending
            .lock()
            .unwrap()
            .insert(version.to_owned(), id);
        id
    }

    async fn rotate(&self, version: &str, conn: &mut ConnectionManager) -> Result<()> {
        self.confirm(version, self.mark_pending(version), conn)
            .await
    }

    async fn confirm(&self, version: &str, id: u128, conn: &mut ConnectionManager) -> Result<()> {
        cmd("SET")
            .arg(version)
            .arg(format!("{id:032x}"))
            .arg("EX")
            .arg(MAX_TTL)
            .query_async::<()>(conn)
            .await?;
        // Uma confirmação atrasada não deve apagar outra invalidação pendente.
        let mut pending = self.0.pending.lock().unwrap();
        if pending.get(version) == Some(&id) {
            pending.remove(version);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_config_and_never_echoes_credentials() {
        for uri in [
            "http://127.0.0.1/",
            "rediss://alice:segredo@db/0#insecure",
            "redis://alice:segredo@db/not-a-number",
            "",
        ] {
            let error = RedisCache::new(uri, "teste", 1).err().unwrap();
            assert!(matches!(error, CacheError::Configuration));
            assert!(!format!("{error:?} {error}").contains("segredo"));
        }
        for (prefix, ttl) in [
            ("teste", 0),
            ("abc", MAX_TTL + 1),
            ("", 1),
            ("a{b}", 1),
            ("a*", 1),
        ] {
            assert!(RedisCache::new("redis://localhost/", prefix, ttl).is_err());
        }
        assert!(RedisCache::new("rediss://localhost/0", "loja.prod:2-v_1", MAX_TTL).is_ok());
    }

    #[test]
    fn keys_have_unambiguous_boundaries_and_no_raw_identifiers() {
        let cache = RedisCache::new("redis://localhost/", "loja", 1).unwrap();
        let version = cache.version("clientes");
        let key = data_key(&version, "123", "alice", "nome=bob");
        assert!(!key.contains("clientes"));
        assert!(!key.contains("alice"));
        assert!(!key.contains("bob"));
        assert_ne!(key, data_key(&version, "123", "alicenome=", "bob"));
        assert_ne!(key, data_key(&version, "124", "alice", "nome=bob"));
        assert_ne!(version, cache.version("produtos"));
    }

    #[tokio::test]
    async fn refuses_foreign_ticket_and_large_value_before_connecting() {
        let cache = RedisCache::new("redis://localhost/", "loja", 1).unwrap();
        let other = RedisCache::new("redis://localhost/", "loja", 1).unwrap();
        let ticket = || Ticket {
            owner: cache.0.clone(),
            key: "abc".to_owned(),
        };
        assert!(matches!(
            other.store(ticket(), &Value::Null).await,
            Err(CacheError::ForeignTicket)
        ));
        let large = Value::String("x".repeat(MAX_BYTES));
        assert!(matches!(
            cache.store(ticket(), &large).await,
            Err(CacheError::Payload)
        ));
        assert!(!cache.0.connection.initialized());
    }

    #[tokio::test]
    async fn unresponsive_server_has_a_deadline_and_leaves_invalidation_pending() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let uri = format!("redis://{}/", listener.local_addr().unwrap());
        let cache = RedisCache::new(&uri, "loja", 1).unwrap();
        let result = timeout(Duration::from_secs(2), cache.invalidate("items"))
            .await
            .unwrap();
        assert!(matches!(result, Err(CacheError::Unavailable)));
        assert!(
            cache
                .0
                .pending
                .lock()
                .unwrap()
                .contains_key(&cache.version("items"))
        );
    }

    async fn miss(cache: &RedisCache, scope: &str, key: &str) -> Ticket {
        match cache.lookup("produtos", scope, key).await.unwrap() {
            Lookup::Miss(ticket) => ticket,
            Lookup::Hit(_) => panic!("esperava um cache miss"),
        }
    }

    #[tokio::test]
    #[ignore = "requer ARARA_REDIS_TEST_URL em uma instância descartável"]
    async fn redis_live_scopes_invalidation_races_eviction_and_expiry() {
        let url = env::var("ARARA_REDIS_TEST_URL").unwrap();
        let prefix = format!("arara-test-{:032x}", rand::random::<u128>());
        let cache = RedisCache::new(&url, &prefix, 60).unwrap();
        let replica = RedisCache::new(&url, &prefix, 60).unwrap();
        let record = json!({"id":1, "nome":"arara"});
        let ticket = miss(&cache, "alice", "1").await;
        cache.clone().store(ticket, &record).await.unwrap();
        assert!(
            matches!(replica.lookup("produtos","alice","1").await.unwrap(),
            Lookup::Hit(body) if body == record)
        );
        let _ = miss(&cache, "bob", "1").await;
        let _ = miss(&cache, "alice", "2").await;
        let late = miss(&cache, "alice", "lista").await;
        replica.invalidate("produtos").await.unwrap();
        cache.store(late, &record).await.unwrap();
        let _ = miss(&cache, "alice", "lista").await;
        let ticket = miss(&cache, "alice", "1").await;
        cache.store(ticket, &record).await.unwrap();
        // Uma invalidação interrompida será reparada na próxima consulta local.
        let version = cache.version("produtos");
        cache.mark_pending(&version);
        let ticket = miss(&cache, "alice", "1").await;
        cache.store(ticket, &record).await.unwrap();
        let mut conn = cache.connection().await.unwrap();
        cmd("DEL")
            .arg(&version)
            .query_async::<()>(&mut conn)
            .await
            .unwrap();
        let _ = miss(&replica, "alice", "1").await;
        let quick = RedisCache::new(&url, &prefix, 1).unwrap();
        quick
            .store(miss(&quick, "alice", "1").await, &record)
            .await
            .unwrap();
        assert!(matches!(
            cache.lookup("produtos", "alice", "1").await.unwrap(),
            Lookup::Hit(_)
        ));
        tokio::time::sleep(Duration::from_millis(1050)).await;
        let _ = miss(&cache, "alice", "1").await;
        cmd("DEL")
            .arg(version)
            .query_async::<()>(&mut conn)
            .await
            .unwrap();
    }
}
