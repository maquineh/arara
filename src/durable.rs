//! Barramento persistente com confirmação no Kafka ou no RabbitMQ.
//!
//! O produtor e o consumidor podem receber duplicatas. Nas retentativas,
//! preserve o mesmo [Event::id] e deduplique no destino. Veja `docs/durable.md`.
mod kafka;
mod rabbit;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    env,
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::{
    sync::{RwLock, watch},
    time::timeout,
};

const MAX_BYTES: usize = 256 * 1024;
const WAIT: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("configuração inválida do barramento persistente")]
    Configuration,
    #[error("evento inválido ou acima de 256 KiB")]
    InvalidEvent,
    #[error("broker indisponível ou operação recusada")]
    Broker,
    #[error("tempo de espera do broker esgotado")]
    Timeout,
    #[error("publicação sem confirmação")]
    Unconfirmed,
    #[error("consumo interrompido para reentrega sem confirmação")]
    Retry,
    #[error("barramento encerrado")]
    Closed,
}

/// `Retry` interrompe o consumidor sem confirmar o evento. `Reject` exige que
/// o broker confirme uma cópia na fila ou tópico de falhas antes do ACK.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HandlerError {
    #[error("falha transitória")]
    Retry,
    #[error("falha permanente")]
    Reject,
}

type Result<T> = std::result::Result<T, Error>;

async fn bounded<T>(op: impl Future<Output = Result<T>>) -> Result<T> {
    timeout(WAIT, op).await.map_err(|_| Error::Timeout)?
}

fn valid(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// O tenant é um rótulo de roteamento. A aplicação deve autorizar a operação.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub id: String,
    pub tenant: String,
    pub topic: String,
    pub data: Value,
}

impl Event {
    pub fn new(tenant: &str, topic: &str, data: Value) -> Result<Self> {
        let event = Self {
            id: format!("{:032x}", rand::random::<u128>()),
            tenant: tenant.into(),
            topic: topic.into(),
            data,
        };
        event.validate()?;
        Ok(event)
    }

    pub fn typed<T: Serialize>(tenant: &str, topic: &str, data: T) -> Result<Self> {
        Self::new(
            tenant,
            topic,
            serde_json::to_value(data).map_err(|_| Error::InvalidEvent)?,
        )
    }

    pub fn payload<T: DeserializeOwned>(&self) -> Result<T> {
        T::deserialize(&self.data).map_err(|_| Error::InvalidEvent)
    }

    pub fn validate(&self) -> Result<()> {
        self.encode().map(|_| ())
    }

    fn encode(&self) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self).map_err(|_| Error::InvalidEvent)?;
        // Impede que o produtor envie dados que o consumidor não decodifica.
        Self::decode(&bytes).ok_or(Error::InvalidEvent)?;
        Ok(bytes)
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_BYTES || !bytes.trim_ascii_start().starts_with(b"{") {
            return None;
        }
        let event: Self = serde_json::from_slice(bytes).ok()?;
        (valid(&event.id) && valid(&event.tenant) && valid(&event.topic)).then_some(event)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BusSnapshot {
    pub backend: String,
    pub published: u64,
    pub failures: u64,
    pub consumed: u64,
    pub retried: u64,
    pub rejected: u64,
    pub closed: bool,
}

enum Backend {
    Rabbit(Box<rabbit::Rabbit>),
    Kafka(kafka::Kafka),
}

struct Inner {
    backend: Backend,
    prefix: String,
    groups: Vec<String>,
    closed: watch::Sender<bool>,
    drain: RwLock<()>,
    published: AtomicU64,
    failures: AtomicU64,
    consumed: AtomicU64,
    retried: AtomicU64,
    rejected: AtomicU64,
}

/// Clones compartilham o produtor, os contadores e o encerramento.
/// Conectar ao broker é responsabilidade das operações, permitindo que a
/// API com outbox aceite transações durante uma indisponibilidade.
#[derive(Clone)]
pub struct DurableBus(Arc<Inner>);

fn setting(key: &str) -> Result<Option<String>> {
    env::var_os(key)
        .map(|s| s.into_string().map_err(|_| Error::Configuration))
        .transpose()
}

fn required(key: &str) -> Result<String> {
    setting(key)?.ok_or(Error::Configuration)
}

impl DurableBus {
    /// Sem `ARARA_DURABLE_BACKEND`, o barramento persistente fica desativado.
    pub async fn from_env() -> Result<Option<Self>> {
        Self::from_env_for("arara").await
    }

    /// Usa o prefixo indicado quando `ARARA_DURABLE_PREFIX` estiver ausente.
    pub async fn from_env_for(default_prefix: &str) -> Result<Option<Self>> {
        let Some(backend) = setting("ARARA_DURABLE_BACKEND")? else {
            return Ok(None);
        };
        let prefix = setting("ARARA_DURABLE_PREFIX")?.unwrap_or_else(|| default_prefix.to_owned());
        let list = setting("ARARA_DURABLE_GROUPS")?.unwrap_or_else(|| "default".into());
        let groups: Vec<_> = list.split(',').map(str::trim).collect();
        let bus = match backend.as_str() {
            "rabbitmq" => Self::rabbitmq(&required("ARARA_RABBITMQ_URL")?, &prefix, &groups)?,
            "kafka" => {
                let tls = match setting("ARARA_KAFKA_TLS")?.as_deref() {
                    None | Some("1") => true,
                    Some("0") => false,
                    _ => return Err(Error::Configuration),
                };
                let user = setting("ARARA_KAFKA_USERNAME")?;
                let pass = setting("ARARA_KAFKA_PASSWORD")?;
                let auth = match (user.as_deref(), pass.as_deref()) {
                    (None, None) => None,
                    (Some(u), Some(p)) => Some((u, p)),
                    _ => return Err(Error::Configuration),
                };
                Self::kafka(
                    &required("ARARA_KAFKA_BROKERS")?,
                    &prefix,
                    &groups,
                    tls,
                    auth,
                )?
            }
            _ => return Err(Error::Configuration),
        };
        Ok(Some(bus))
    }

    /// Cada grupo RabbitMQ recebe uma cópia em uma fila durável própria.
    pub fn rabbitmq(url: &str, prefix: &str, groups: &[&str]) -> Result<Self> {
        Self::build(
            Backend::Rabbit(Box::new(rabbit::Rabbit::new(url)?)),
            prefix,
            groups,
        )
    }

    /// Autenticação opcional com SCRAM-SHA-512 sobre TLS.
    pub fn kafka(
        brokers: &str,
        prefix: &str,
        groups: &[&str],
        tls: bool,
        auth: Option<(&str, &str)>,
    ) -> Result<Self> {
        Self::build(
            Backend::Kafka(kafka::Kafka::new(brokers, tls, auth)?),
            prefix,
            groups,
        )
    }

    fn build(backend: Backend, prefix: &str, groups: &[&str]) -> Result<Self> {
        if !valid(prefix)
            || prefix.len() > 64
            || !prefix.as_bytes()[0].is_ascii_alphanumeric()
            || prefix == "amq"
            || prefix.starts_with("amq.")
            || !(1..=32).contains(&groups.len())
            || groups
                .iter()
                .enumerate()
                .any(|(i, g)| !valid(g) || groups[..i].contains(g))
        {
            return Err(Error::Configuration);
        }
        Ok(Self(Arc::new(Inner {
            backend,
            prefix: prefix.to_owned(),
            groups: groups.iter().map(|s| s.to_string()).collect(),
            closed: watch::channel(false).0,
            drain: RwLock::default(),
            published: AtomicU64::default(),
            failures: AtomicU64::default(),
            consumed: AtomicU64::default(),
            retried: AtomicU64::default(),
            rejected: AtomicU64::default(),
        })))
    }

    pub fn snapshot(&self) -> BusSnapshot {
        let b = &self.0;
        BusSnapshot {
            backend: match b.backend {
                Backend::Rabbit(_) => "rabbitmq",
                Backend::Kafka(_) => "kafka",
            }
            .into(),
            published: b.published.load(Relaxed),
            failures: b.failures.load(Relaxed),
            consumed: b.consumed.load(Relaxed),
            retried: b.retried.load(Relaxed),
            rejected: b.rejected.load(Relaxed),
            closed: *b.closed.borrow(),
        }
    }

    fn group_name(&self, tenant: &str, topic: &str, group: &str) -> String {
        let digest = Sha256::digest(format!("{tenant}:{topic}:{group}"));
        format!("{}.events.v1.{digest:x}", self.0.prefix)
    }

    /// Nome físico da fila RabbitMQ ou do tópico Kafka, para provisionar ACLs e retenção.
    pub fn destination(&self, tenant: &str, topic: &str, group: &str) -> Result<String> {
        if !valid(tenant) || !valid(topic) || !self.0.groups.iter().any(|g| g == group) {
            return Err(Error::Configuration);
        }
        let suffix = match self.0.backend {
            Backend::Rabbit(_) => group,
            Backend::Kafka(_) => "",
        };
        Ok(self.group_name(tenant, topic, suffix))
    }

    /// Nome físico da fila ou tópico de falhas, específico para cada grupo.
    pub fn dead_destination(&self, tenant: &str, topic: &str, group: &str) -> Result<String> {
        self.destination(tenant, topic, group)?;
        Ok(format!("{}.dead", self.group_name(tenant, topic, group)))
    }

    /// Aguarda o delivery report Kafka ou o publisher confirm de todas as filas.
    /// Se falhar, o resultado pode ser parcial. Repita com o mesmo id.
    pub async fn publish(&self, event: &Event) -> Result<()> {
        let bytes = event.encode()?;
        let b = &self.0;
        let result = bounded(async {
            let _active = b.drain.read().await;
            if *b.closed.borrow() {
                return Err(Error::Closed);
            }
            match &b.backend {
                Backend::Rabbit(rabbit) => {
                    let targets: Vec<_> = b
                        .groups
                        .iter()
                        .map(|group| self.group_name(&event.tenant, &event.topic, group))
                        .collect();
                    rabbit.send(&targets, &event.id, &bytes).await
                }
                Backend::Kafka(kafka) => {
                    let target = self.group_name(&event.tenant, &event.topic, "");
                    kafka.send(&target, &event.id, &bytes).await
                }
            }
        })
        .await;
        if result.is_ok() {
            b.published.fetch_add(1, Relaxed);
        } else {
            b.failures.fetch_add(1, Relaxed);
        }
        result
    }

    /// Processa um evento por vez, sem confirmar antes de `handler` terminar.
    /// Em `Retry` retorna [Error::Retry]. Inicie outro consumo após uma espera.
    /// Ao sinalizar `stop` a tarefa finaliza o evento corrente antes de sair.
    pub async fn consume<H, F>(
        &self,
        tenant: &str,
        topic: &str,
        group: &str,
        mut handler: H,
        stop: impl Future<Output = ()>,
    ) -> Result<()>
    where
        H: FnMut(Event) -> F,
        F: Future<Output = std::result::Result<(), HandlerError>>,
    {
        let target = self.destination(tenant, topic, group)?;
        let dead = self.dead_destination(tenant, topic, group)?;
        let mut closed = self.0.closed.subscribe();
        if *closed.borrow() {
            return Err(Error::Closed);
        }
        let result = async {
            let mut reader = match &self.0.backend {
                Backend::Rabbit(b) => Reader::Rabbit(Box::new(bounded(b.reader(&target)).await?)),
                Backend::Kafka(k) => {
                    Reader::Kafka(k.reader(&target, &self.group_name(tenant, topic, group))?)
                }
            };
            tokio::pin!(stop);
            let outcome = async {
                loop {
                    let msg = tokio::select! {
                        biased;
                        _=&mut stop=>break Ok(()),
                        _=closed.wait_for(|v|*v)=>break Ok(()),
                        next=reader.recv()=>next?,
                    };
                    let event = Event::decode(msg.data())
                        .filter(|e| e.tenant == tenant && e.topic == topic);
                    let action = match event {
                        Some(e) => handler(e).await,
                        None => Err(HandlerError::Reject),
                    };
                    let counter = match action {
                        Ok(()) => &self.0.consumed,
                        Err(HandlerError::Retry) => {
                            self.0.retried.fetch_add(1, Relaxed);
                            return Err(Error::Retry);
                        }
                        Err(HandlerError::Reject) => {
                            self.quarantine(&dead, msg.data()).await?;
                            &self.0.rejected
                        }
                    };
                    reader.ack(&msg).await?;
                    counter.fetch_add(1, Relaxed);
                }
            }
            .await;
            let ended = reader.close().await;
            outcome.and(ended)
        }
        .await;
        if result.as_ref().is_err_and(|e| *e != Error::Retry) {
            self.0.failures.fetch_add(1, Relaxed);
        }
        result
    }

    async fn quarantine(&self, target: &str, bytes: &[u8]) -> Result<()> {
        let key = format!("{:x}", Sha256::digest(bytes));
        bounded(async {
            let _active = self.0.drain.read().await;
            if *self.0.closed.borrow() {
                return Err(Error::Closed);
            }
            match &self.0.backend {
                Backend::Rabbit(r) => r.send(&[target.into()], &key, bytes).await,
                Backend::Kafka(k) => k.send(target, &key, bytes).await,
            }
        })
        .await
    }

    /// Interrompe novas operações, sinaliza os consumidores e drena o produtor.
    /// Aguarde as tarefas dos consumidores para garantir o término dos handlers.
    pub async fn shutdown(&self) -> Result<()> {
        let b = &self.0;
        b.closed.send_replace(true);
        bounded(async {
            let _drain = b.drain.write().await;
            match &b.backend {
                Backend::Rabbit(r) => r.shutdown().await,
                Backend::Kafka(k) => k.shutdown().await,
            }
        })
        .await
    }
}

enum Reader {
    Rabbit(Box<rabbit::Reader>),
    Kafka(kafka::Reader),
}

enum Message {
    Rabbit(Box<lapin::message::Delivery>),
    Kafka(kafka::Record),
}

impl Message {
    fn data(&self) -> &[u8] {
        match self {
            Self::Rabbit(d) => &d.data,
            Self::Kafka(r) => &r.data,
        }
    }
}

impl Reader {
    async fn recv(&mut self) -> Result<Message> {
        match self {
            Self::Rabbit(r) => r.recv().await.map(Box::new).map(Message::Rabbit),
            Self::Kafka(k) => k.recv().await.map(Message::Kafka),
        }
    }
    async fn ack(&self, msg: &Message) -> Result<()> {
        match (self, msg) {
            (Self::Rabbit(_), Message::Rabbit(d)) => {
                bounded(async {
                    d.ack(Default::default()).await?;
                    Ok(())
                })
                .await
            }
            (Self::Kafka(k), Message::Kafka(r)) => k.ack(r).await,
            _ => Err(Error::Broker),
        }
    }
    async fn close(self) -> Result<()> {
        match self {
            Self::Rabbit(r) => r.close().await,
            Self::Kafka(k) => k.close().await,
        }
    }
}
