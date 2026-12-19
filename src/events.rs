//! Redis Pub/Sub entre réplicas com uma ponte para [`EventHub`].
//! Use um barramento por hub. Não há histórico nem reentrega automática.
use crate::realtime::{EventHub, Subscription};
use futures_util::StreamExt;
use redis::{
    Client,
    aio::{ConnectionManager, ConnectionManagerConfig, PubSub},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    env,
    marker::PhantomData,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::{
    sync::{broadcast::error::RecvError, watch},
    time::{self, timeout},
};

const CONNECT: Duration = Duration::from_secs(5);
const SEND: Duration = Duration::from_millis(500);
const MAX_BYTES: usize = 256 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum EventError {
    #[error("URL Redis ou prefixo do barramento inválido")]
    Configuration,
    #[error("tenant ou tópico inválido")]
    Scope,
    #[error("evento incompatível com o tipo esperado ou envelope JSON maior que 256 KiB")]
    Payload,
    #[error("barramento Redis indisponível")]
    Unavailable,
    #[error("barramento encerrado")]
    Closed,
    #[error(transparent)]
    Receive(#[from] RecvError),
}

type Result<T> = std::result::Result<T, EventError>;

/// Estatísticas desta instância desde a conexão inicial.
#[derive(Debug, Serialize)]
pub struct EventSnapshot {
    /// Estado observado da assinatura Redis.
    pub connected: bool,
    /// Publicações confirmadas pelo Redis, inclusive sem receptores.
    pub published: u64,
    /// Mensagens válidas de outras instâncias.
    pub received: u64,
    pub failures: u64,
    pub rejected: u64,
    pub reconnects: u64,
}

#[derive(Default)]
struct Counters {
    connected: AtomicBool,
    published: AtomicU64,
    received: AtomicU64,
    failures: AtomicU64,
    rejected: AtomicU64,
    reconnects: AtomicU64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Envelope<T> {
    origin: [u8; 16],
    data: T,
}

fn valid(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn scope(tenant: &str, topic: &str) -> Result<()> {
    if !valid(tenant) || !valid(topic) {
        return Err(EventError::Scope);
    }
    Ok(())
}

fn decode(raw: &[u8]) -> Result<Envelope<Value>> {
    if raw.len() > MAX_BYTES {
        return Err(EventError::Payload);
    }
    serde_json::from_slice(raw).map_err(|_| EventError::Payload)
}

/// Clone compartilha conexões e identidade de origem.
#[derive(Clone)]
pub struct EventBus {
    bridge: Arc<Bridge>,
    publisher: watch::Sender<Option<ConnectionManager>>,
}

struct Bridge {
    hub: EventHub,
    origin: [u8; 16],
    prefix: String,
    stats: Counters,
}

/// Assinatura local tipada. Um consumidor lento recebe
/// [`EventError::Receive`] com [`RecvError::Lagged`].
pub struct EventSubscription<T> {
    inner: Subscription,
    marker: PhantomData<fn() -> T>,
}

impl<T: DeserializeOwned> EventSubscription<T> {
    pub async fn recv(&mut self) -> Result<T> {
        let raw = self.inner.recv().await?;
        serde_json::from_str(&raw).map_err(|_| EventError::Payload)
    }
}

impl EventBus {
    /// Sem ARARA_EVENT_BUS_URL, mantém somente o hub local.
    pub async fn from_env(hub: EventHub) -> Result<Option<Self>> {
        Self::from_env_for(hub, "arara").await
    }

    /// A CLI usa o nome da aplicação como prefixo padrão para separar projetos.
    pub(crate) async fn from_env_for(hub: EventHub, default_prefix: &str) -> Result<Option<Self>> {
        let Some(url) = env::var_os("ARARA_EVENT_BUS_URL") else {
            return Ok(None);
        };
        let prefix = env::var_os("ARARA_EVENT_BUS_PREFIX").unwrap_or_else(|| default_prefix.into());
        Self::connect(
            url.to_str().ok_or(EventError::Configuration)?,
            prefix.to_str().ok_or(EventError::Configuration)?,
            hub,
        )
        .await
        .map(Some)
    }

    /// Retorna após confirmar a assinatura. Não inclui URLs ou dados nos erros.
    pub async fn connect(url: &str, prefix: &str, hub: EventHub) -> Result<Self> {
        let parsed = url::Url::parse(url).map_err(|_| EventError::Configuration)?;
        if !valid(prefix)
            || !matches!(parsed.scheme(), "redis" | "rediss")
            || parsed.host().is_none()
            || parsed.fragment().is_some()
        {
            return Err(EventError::Configuration);
        }
        let client = Client::open(url).map_err(|_| EventError::Configuration)?;
        let bridge = Arc::new(Bridge {
            hub,
            origin: rand::random(),
            prefix: format!("{prefix}:events:v1:"),
            stats: Counters::default(),
        });
        let config = ConnectionManagerConfig::new()
            .set_number_of_retries(0)
            .set_connection_timeout(CONNECT)
            .set_response_timeout(SEND);
        let publisher = ConnectionManager::new_with_config(client.clone(), config)
            .await
            .map_err(|_| EventError::Unavailable)?;
        let sub = bridge.listen(&client).await?;
        bridge.stats.connected.store(true, Relaxed);
        let (publisher, mut shutdown) = watch::channel(Some(publisher));
        let worker = bridge.clone();
        tokio::spawn(async move {
            // O último Sender solto também encerra a tarefa, inclusive durante o backoff.
            tokio::select! {
                biased;
                _ = shutdown.changed() => (),
                _ = worker.run(client, sub) => (),
            }
            worker.stats.connected.store(false, Relaxed);
        });
        Ok(Self { bridge, publisher })
    }

    /// Encerramento compartilhado e idempotente. O EventHub continua independente.
    pub async fn shutdown(&self) {
        self.publisher.send_replace(None);
        self.publisher.closed().await;
    }

    pub fn snapshot(&self) -> EventSnapshot {
        let stats = &self.bridge.stats;
        EventSnapshot {
            connected: stats.connected.load(Relaxed),
            published: stats.published.load(Relaxed),
            received: stats.received.load(Relaxed),
            failures: stats.failures.load(Relaxed),
            rejected: stats.rejected.load(Relaxed),
            reconnects: stats.reconnects.load(Relaxed),
        }
    }

    pub fn subscribe<T: DeserializeOwned>(
        &self,
        tenant: &str,
        topic: &str,
    ) -> Result<EventSubscription<T>> {
        scope(tenant, topic)?;
        if self.publisher.borrow().is_none() {
            return Err(EventError::Closed);
        }
        Ok(EventSubscription {
            inner: self.bridge.hub.subscribe(tenant, topic),
            marker: PhantomData,
        })
    }

    /// Entrega ao hub local uma vez antes de PUBLISH. Se o transporte falhar,
    /// a entrega remota é incerta. Não repita a entrega local.
    pub async fn publish<T: Serialize>(&self, tenant: &str, topic: &str, data: T) -> Result<()> {
        scope(tenant, topic)?;
        let mut publisher = self.publisher.borrow().clone().ok_or(EventError::Closed)?;
        let b = &self.bridge;
        let raw = serde_json::to_vec(&Envelope {
            origin: b.origin,
            data,
        })
        .map_err(|_| EventError::Payload)?;
        // Aplica exatamente os mesmos limites de tamanho e profundidade em ambas as pontas.
        let event = decode(&raw)?;
        b.hub.publish(tenant, topic, event.data);
        let channel = format!("{}{tenant}:{topic}", b.prefix);
        let mut cmd = redis::cmd("PUBLISH");
        cmd.arg(channel).arg(raw);
        if !matches!(
            timeout(SEND, cmd.query_async::<u64>(&mut publisher)).await,
            Ok(Ok(_))
        ) {
            b.stats.failures.fetch_add(1, Relaxed);
            return Err(EventError::Unavailable);
        }
        b.stats.published.fetch_add(1, Relaxed);
        Ok(())
    }
}

impl Bridge {
    async fn listen(&self, client: &Client) -> Result<PubSub> {
        let subscribe = async {
            let mut sub = client.get_async_pubsub().await?;
            sub.psubscribe(format!("{}*", self.prefix)).await?;
            Ok::<_, redis::RedisError>(sub)
        };
        timeout(CONNECT, subscribe)
            .await
            .map_err(|_| EventError::Unavailable)?
            .map_err(|_| EventError::Unavailable)
    }

    fn receive(&self, channel: &str, raw: &[u8]) -> Result<()> {
        let (tenant, topic) = channel
            .strip_prefix(&self.prefix)
            .and_then(|suffix| suffix.split_once(':'))
            .ok_or(EventError::Scope)?;
        scope(tenant, topic)?;
        let event = decode(raw)?;
        if event.origin != self.origin {
            self.hub.publish(tenant, topic, event.data);
            self.stats.received.fetch_add(1, Relaxed);
        }
        Ok(())
    }

    async fn consume(&self, sub: PubSub) {
        let (mut sink, mut stream) = sub.split();
        let mut heartbeat = time::interval(Duration::from_secs(15));
        heartbeat.tick().await;
        loop {
            tokio::select! {
                next = stream.next() => {
                    let Some(msg) = next else { break };
                    if self.receive(msg.get_channel_name(), msg.get_payload_bytes()).is_err() {
                        self.stats.rejected.fetch_add(1, Relaxed);
                    }
                }
                _ = heartbeat.tick() => {
                    if !matches!(timeout(CONNECT, sink.ping::<()>()).await, Ok(Ok(()))) {
                        break;
                    }
                }
            }
        }
    }

    async fn run(&self, client: Client, mut sub: PubSub) {
        loop {
            self.consume(sub).await;
            self.stats.connected.store(false, Relaxed);
            let mut delay = Duration::from_millis(100);
            sub = loop {
                self.stats.failures.fetch_add(1, Relaxed);
                time::sleep(delay).await;
                if let Ok(next) = self.listen(&client).await {
                    break next;
                }
                delay = (delay * 2).min(Duration::from_secs(10));
            };
            self.stats.reconnects.fetch_add(1, Relaxed);
            self.stats.connected.store(true, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_cannot_cross_namespaces_or_select_patterns() {
        for invalid in [
            "",
            "*",
            "a:b",
            "a?",
            "[abc]",
            "a b",
            "a\n",
            &"x".repeat(129),
        ] {
            assert!(scope(invalid, "ok").is_err());
            assert!(scope("ok", invalid).is_err());
        }
        assert!(scope("loja_a", "pedido.criado-1").is_ok());
    }

    #[tokio::test]
    async fn invalid_configuration_never_discloses_credentials() {
        for (url, prefix) in [
            ("http://user:password@example.test", "ok"),
            ("redis://user:password@example.test/#insecure", "ok"),
            ("redis://user:password@example.test", "*"),
        ] {
            let err = EventBus::connect(url, prefix, EventHub::default())
                .await
                .err()
                .unwrap();
            assert!(matches!(err, EventError::Configuration));
            assert!(!format!("{err:?} {err}").contains("password"));
        }
    }

    #[tokio::test]
    async fn bridge_checks_prefix_origin_and_envelope_before_delivery() {
        let bridge = Bridge {
            origin: [0; 16],
            prefix: "demo:events:v1:".into(),
            stats: Counters::default(),
            hub: EventHub::default(),
        };
        let channel = "demo:events:v1:acme:pedidos";
        let payload = |id| {
            serde_json::to_vec(&Envelope {
                origin: [id; 16],
                data: id,
            })
            .unwrap()
        };
        let mut sub = EventSubscription::<u8> {
            inner: bridge.hub.subscribe("acme", "pedidos"),
            marker: PhantomData,
        };
        bridge.receive(channel, &payload(0)).unwrap();
        assert!(
            bridge
                .receive("outra:events:v1:acme:pedidos", &payload(1))
                .is_err()
        );
        assert!(
            bridge
                .receive(&format!("{channel}:outro"), &payload(1))
                .is_err()
        );
        assert!(bridge.receive(channel, br#"{"data":2}"#).is_err());
        assert!(bridge.receive(channel, &vec![0; MAX_BYTES + 1]).is_err());
        bridge.receive(channel, &payload(3)).unwrap();
        assert_eq!(sub.recv().await.unwrap(), 3);
        assert_eq!(bridge.stats.received.load(Relaxed), 1);
        bridge.hub.publish("acme", "pedidos", json!("incompatível"));
        assert!(matches!(sub.recv().await, Err(EventError::Payload)));
    }

    #[tokio::test]
    #[ignore = "requer ARARA_REDIS_TEST_URL em uma instância descartável"]
    async fn redis_live_uses_one_local_delivery_and_isolated_remote_events() {
        let url = env::var("ARARA_REDIS_TEST_URL").unwrap();
        let prefix = format!("events-{:x}", rand::random::<u64>());
        let a = EventBus::connect(&url, &prefix, EventHub::default())
            .await
            .unwrap();
        let hub = EventHub::default();
        let b = EventBus::connect(&url, &prefix, hub.clone()).await.unwrap();
        let other = EventBus::connect(&url, &format!("{prefix}2"), EventHub::default())
            .await
            .unwrap();

        let mut local = a.subscribe::<u32>("acme", "pedidos").unwrap();
        let mut remote = hub.subscribe("acme", "pedidos");
        let mut tenant = b.subscribe::<u32>("bravo", "pedidos").unwrap();
        let mut topic = b.subscribe::<u32>("acme", "cadastros").unwrap();
        let mut foreign = other.subscribe::<u32>("acme", "pedidos").unwrap();

        assert!(matches!(
            a.publish("acme", "pedidos", "x".repeat(MAX_BYTES)).await,
            Err(EventError::Payload)
        ));
        // Um emissor incompatível não deve encerrar a escuta nem entregar JSON inválido.
        let mut raw = Client::open(url)
            .unwrap()
            .get_multiplexed_async_connection()
            .await
            .unwrap();
        redis::cmd("PUBLISH")
            .arg(format!("{prefix}:events:v1:acme:pedidos"))
            .arg("invalido")
            .query_async::<u64>(&mut raw)
            .await
            .unwrap();
        for i in 1..=2 {
            a.publish("acme", "pedidos", i).await.unwrap();
            assert_eq!(timeout(CONNECT, local.recv()).await.unwrap().unwrap(), i);
            assert_eq!(
                &*timeout(CONNECT, remote.recv()).await.unwrap().unwrap(),
                i.to_string()
            );
        }

        b.publish("acme", "pedidos", 3).await.unwrap();
        assert_eq!(timeout(CONNECT, local.recv()).await.unwrap().unwrap(), 3);
        assert_eq!(
            &*timeout(CONNECT, remote.recv()).await.unwrap().unwrap(),
            "3"
        );
        tokio::select! {
            _ = local.recv() => panic!("eco local"),
            _ = remote.recv() => panic!("eco remoto"),
            _ = tenant.recv() => panic!("tenant indevido"),
            _ = topic.recv() => panic!("tópico indevido"),
            _ = foreign.recv() => panic!("prefixo indevido"),
            _ = time::sleep(Duration::from_millis(100)) => (),
        }
        assert_eq!(a.snapshot().published, 2);
        assert_eq!(a.snapshot().received, 1);
        assert_eq!(b.snapshot().received, 2);
        assert_eq!(a.snapshot().rejected, 1);
        assert_eq!(b.snapshot().rejected, 1);
        assert_eq!(other.snapshot().rejected, 0);
        let clone = a.clone();
        tokio::join!(
            a.shutdown(),
            clone.shutdown(),
            b.shutdown(),
            other.shutdown()
        );
        assert!(!a.snapshot().connected);
        assert!(matches!(
            clone.publish("acme", "pedidos", 4).await,
            Err(EventError::Closed)
        ));
    }

    #[tokio::test]
    #[ignore = "requer ARARA_REDIS_TEST_URL em uma instância descartável"]
    async fn redis_live_reconnects_after_interruption_and_preserves_local_delivery() {
        use tokio::{
            net::{TcpListener, TcpStream},
            task::JoinSet,
        };
        // Proxy exclusivo do teste para cortar as duas conexões sem interferir
        // em outras aplicações, e sem exigir privilégios administrativos no Redis.
        let target = env::var("ARARA_REDIS_TEST_URL").unwrap();
        let mut endpoint = url::Url::parse(&target).unwrap();
        let upstream = (
            endpoint.host_str().unwrap().to_owned(),
            endpoint.port().unwrap_or(6379),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        endpoint.set_host(Some("127.0.0.1")).unwrap();
        endpoint
            .set_port(Some(listener.local_addr().unwrap().port()))
            .unwrap();
        let (online, mut status) = watch::channel(true);
        let proxy = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    Ok((mut incoming, _)) = listener.accept() => {
                        if *status.borrow() {
                            let mut outgoing = TcpStream::connect(&upstream).await.unwrap();
                            connections.spawn(async move {
                                let _ = tokio::io::copy_bidirectional(&mut incoming, &mut outgoing).await;
                            });
                        }
                    }
                    change = status.changed() => {
                        if change.is_err() { break; }
                        connections.abort_all();
                    }
                }
            }
        });
        let prefix = format!("events-{:x}", rand::random::<u64>());
        let a = EventBus::connect(endpoint.as_str(), &prefix, EventHub::default())
            .await
            .unwrap();
        let b = EventBus::connect(&target, &prefix, EventHub::default())
            .await
            .unwrap();
        let mut sub = a.subscribe::<u8>("acme", "pedidos").unwrap();
        online.send(false).unwrap();
        let wait_for = |connected| {
            let a = a.clone();
            timeout(CONNECT, async move {
                while a.snapshot().connected != connected {
                    time::sleep(Duration::from_millis(10)).await;
                }
            })
        };
        wait_for(false).await.unwrap();
        assert!(matches!(
            a.publish("acme", "pedidos", 1).await,
            Err(EventError::Unavailable)
        ));
        assert_eq!(timeout(CONNECT, sub.recv()).await.unwrap().unwrap(), 1);
        online.send(true).unwrap();
        wait_for(true).await.unwrap();
        assert!(a.snapshot().reconnects > 0);
        b.publish("acme", "pedidos", 2).await.unwrap();
        assert_eq!(timeout(CONNECT, sub.recv()).await.unwrap().unwrap(), 2);
        tokio::join!(a.shutdown(), b.shutdown());
        drop(online);
        proxy.await.unwrap();
    }
}
