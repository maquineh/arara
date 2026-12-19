//! Produtor e worker RabbitMQ para jobs tipados em JSON.
//!
//! A entrega pode se repetir. O handler deve ser idempotente por `(tenant, id)`.
//!
//! ```no_run
//! use arara::jobs::{HandlerError, JobQueue};
//! # async fn exemplo() -> Result<(), Box<dyn std::error::Error>> {
//! let queue = JobQueue::<i64>::from_env().await?;
//! let id = queue.publish("loja_a", 42).await?;
//! queue.work(|job| async move {
//!     if job.payload <= 0 { return Err(HandlerError::Reject); }
//!     // Aqui a aplicação autoriza o tenant e persiste o resultado do job.
//!     Ok(())
//! }, async { let _ = tokio::signal::ctrl_c().await; }).await?;
//! queue.close().await?;
//! # Ok(())
//! # }
//! ```
use std::{env, future::Future, marker::PhantomData, sync::Arc, time::Duration};

use futures_util::StreamExt;
use lapin::{
    BasicProperties, Channel, Connection, ConnectionProperties,
    message::Delivery,
    options::{BasicPublishOptions, QueueDeclareOptions},
    publisher_confirm::Confirmation,
    types::FieldTable,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::value::RawValue;
use tokio::{
    sync::Mutex,
    time::{sleep, timeout},
};

const MAX_BYTES: usize = 1024 * 1024;
const RPC_TIMEOUT: Duration = Duration::from_secs(10);

/// Limite de tentativas de negócio, contando a primeira entrega.
pub const MAX_ATTEMPTS: u8 = 3;

/// Metadados do produtor e o corpo tipado. O tenant é contexto, não credencial.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job<T> {
    pub id: String,
    pub tenant: String,
    pub attempt: u8,
    pub payload: T,
}

/// A aplicação classifica a falha sem transmitir o erro de negócio ao broker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HandlerError {
    #[error("falha transitória")]
    Retry,
    #[error("falha permanente")]
    Reject,
}

/// A API evita expor a URL, o payload e as mensagens internas do broker.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum JobError {
    #[error("URL ou fila RabbitMQ inválida")]
    Configuration,
    #[error("identificador, tenant ou payload de job inválido")]
    InvalidJob,
    #[error("broker RabbitMQ indisponível ou operação AMQP recusada")]
    Broker,
    #[error("tempo de espera RabbitMQ esgotado")]
    Timeout,
    #[error("publicação sem confirmação de roteamento")]
    Unconfirmed,
    #[error("consumidor RabbitMQ interrompido")]
    Interrupted,
}

impl From<lapin::Error> for JobError {
    fn from(_: lapin::Error) -> Self {
        Self::Broker
    }
}

type Result<T> = std::result::Result<T, JobError>;

async fn bounded<T>(task: impl Future<Output = Result<T>>) -> Result<T> {
    timeout(RPC_TIMEOUT, task)
        .await
        .map_err(|_| JobError::Timeout)?
}

fn valid_name(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn valid_config(url: &str, queue: &str) -> bool {
    valid_name(queue)
        && !queue.starts_with("amq.")
        && !queue.ends_with(".dead")
        && url::Url::parse(url).is_ok_and(|u| {
            matches!(u.scheme(), "amqp" | "amqps") && u.host().is_some() && u.fragment().is_none()
        })
}

impl<T: Serialize> Job<T> {
    fn encode(&self) -> Result<Vec<u8>> {
        if !valid_name(&self.tenant) || !valid_name(&self.id) {
            return Err(JobError::InvalidJob);
        }
        let bytes = serde_json::to_vec(self).map_err(|_| JobError::InvalidJob)?;
        if bytes.len() > MAX_BYTES {
            return Err(JobError::InvalidJob);
        }
        Ok(bytes)
    }
}

fn decode<T: DeserializeOwned>(data: &[u8]) -> Option<(Job<&RawValue>, T)> {
    if data.len() > MAX_BYTES || !data.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    let raw: Job<&RawValue> = serde_json::from_slice(data).ok()?;
    if !valid_name(&raw.id)
        || !valid_name(&raw.tenant)
        || !(1..=MAX_ATTEMPTS).contains(&raw.attempt)
    {
        return None;
    }
    let payload = serde_json::from_str(raw.payload.get()).ok()?;
    Some((raw, payload))
}

/// Os clones compartilham a conexão e o canal de publicação.
/// Cada `work` usa um canal separado com prefetch de uma entrega.
pub struct JobQueue<T> {
    broker: Arc<Broker>,
    marker: PhantomData<fn(T)>,
}

struct Broker {
    connection: Connection,
    publisher: Mutex<Option<Channel>>,
    queue: String,
    dead: String,
}

impl<T> Clone for JobQueue<T> {
    fn clone(&self) -> Self {
        Self {
            broker: self.broker.clone(),
            marker: PhantomData,
        }
    }
}

impl<T> JobQueue<T> {
    /// Lê `ARARA_RABBITMQ_URL` e `ARARA_RABBITMQ_QUEUE` (padrão `arara.jobs`).
    pub async fn from_env() -> Result<Self> {
        let url = env::var("ARARA_RABBITMQ_URL").map_err(|_| JobError::Configuration)?;
        let queue = match env::var("ARARA_RABBITMQ_QUEUE") {
            Ok(name) => name,
            Err(env::VarError::NotPresent) => "arara.jobs".into(),
            Err(_) => return Err(JobError::Configuration),
        };
        Self::connect(&url, &queue).await
    }

    /// Conecta com AMQP ou AMQPS e declara duas filas duráveis, `queue` e `queue.dead`.
    pub async fn connect(url: &str, queue: &str) -> Result<Self> {
        if !valid_config(url, queue) {
            return Err(JobError::Configuration);
        }
        bounded(async {
            let options = ConnectionProperties::default()
                .with_executor(tokio_executor_trait::Tokio::current())
                .with_reactor(async_reactor_trait::AsyncIo);
            let connection = Connection::connect(url, options).await?;
            let publisher = connection.create_channel().await?;
            let dead = format!("{queue}.dead");
            for name in [&dead[..], queue] {
                publisher
                    .queue_declare(
                        name,
                        QueueDeclareOptions {
                            durable: true,
                            ..Default::default()
                        },
                        FieldTable::default(),
                    )
                    .await?;
            }
            publisher.confirm_select(Default::default()).await?;
            Ok(Self {
                broker: Arc::new(Broker {
                    connection,
                    publisher: Mutex::new(Some(publisher)),
                    queue: queue.to_owned(),
                    dead,
                }),
                marker: PhantomData,
            })
        })
        .await
    }

    /// Encerra a conexão de todos os clones. Finalize os workers primeiro.
    pub async fn close(&self) -> Result<()> {
        bounded(async { Ok(self.broker.connection.close(200, "OK").await?) }).await
    }
}

impl<T: Serialize> JobQueue<T> {
    /// Publica com um identificador aleatório e devolve o ID após o publisher confirm.
    pub async fn publish(&self, tenant: &str, payload: T) -> Result<String> {
        let id = format!("{:032x}", rand::random::<u128>());
        self.publish_with_id(&id, tenant, payload).await?;
        Ok(id)
    }

    /// Use um ID estável para repetir uma publicação com resultado incerto.
    /// A deduplicação é responsabilidade da aplicação consumidora.
    pub async fn publish_with_id(&self, id: &str, tenant: &str, payload: T) -> Result<()> {
        let data = Job {
            id: id.to_owned(),
            tenant: tenant.to_owned(),
            attempt: 1,
            payload,
        }
        .encode()?;
        // basic.return não identifica por si só qual confirmação acompanha.
        // Mantenha uma publicação por vez no canal. Após timeout ou cancelamento,
        // descarte o canal com a confirmação incerta antes de atender outro clone.
        bounded(async {
            let mut slot = self.broker.publisher.lock().await;
            let channel = match slot.take() {
                Some(channel) => channel,
                None => {
                    let new = self.broker.connection.create_channel().await?;
                    new.confirm_select(Default::default()).await?;
                    new
                }
            };
            let result = send(&channel, &self.broker.queue, &data, Some(id), "arara.job").await;
            if matches!(result, Ok(()) | Err(JobError::Unconfirmed)) {
                *slot = Some(channel);
            }
            result
        })
        .await
    }
}

async fn send(
    channel: &Channel,
    target: &str,
    bytes: &[u8],
    id: Option<&str>,
    kind: &str,
) -> Result<()> {
    let mut props = BasicProperties::default()
        .with_delivery_mode(2)
        .with_content_type(
            if id.is_some() {
                "application/json"
            } else {
                "application/octet-stream"
            }
            .into(),
        )
        .with_type(kind.into());
    if let Some(id) = id {
        props = props.with_message_id(id.into());
    }
    bounded(async {
        let options = BasicPublishOptions {
            mandatory: true,
            ..Default::default()
        };
        let confirm = channel
            .basic_publish("", target, options, bytes, props)
            .await?
            .await?;
        // O ACK de uma mensagem devolvida por falta de rota não indica entrega.
        if matches!(confirm, Confirmation::Ack(None)) {
            Ok(())
        } else {
            Err(JobError::Unconfirmed)
        }
    })
    .await
}

impl<T: DeserializeOwned> JobQueue<T> {
    /// Processa uma mensagem por vez e termina o trabalho corrente antes de sair.
    /// `Retry` permite mais duas tentativas, `Reject` transfere direto para `.dead`.
    pub async fn work<H, F>(&self, mut handler: H, shutdown: impl Future<Output = ()>) -> Result<()>
    where
        H: FnMut(Job<T>) -> F,
        F: Future<Output = std::result::Result<(), HandlerError>>,
    {
        let (channel, mut consumer) = bounded(async {
            let channel = self.broker.connection.create_channel().await?;
            channel.confirm_select(Default::default()).await?;
            channel.basic_qos(1, Default::default()).await?;
            let consumer = channel
                .basic_consume(
                    &self.broker.queue,
                    "",
                    Default::default(),
                    FieldTable::default(),
                )
                .await?;
            Ok((channel, consumer))
        })
        .await?;
        tokio::pin!(shutdown);
        let result = loop {
            let delivery = tokio::select! {
                biased;
                _ = &mut shutdown => break Ok(()),
                message = consumer.next() => match message {
                    Some(Ok(delivery)) => delivery,
                    Some(Err(_)) | None => break Err(JobError::Interrupted),
                },
            };
            if let Err(error) = self.process(&channel, delivery, &mut handler).await {
                break Err(error);
            }
        };
        // Fechar o canal também devolve ao broker as entregas ainda sem ACK.
        let closed = bounded(async { Ok(channel.close(200, "OK").await?) }).await;
        result.and(closed)
    }

    async fn process<H, F>(
        &self,
        channel: &Channel,
        delivery: Delivery,
        handler: &mut H,
    ) -> Result<()>
    where
        H: FnMut(Job<T>) -> F,
        F: Future<Output = std::result::Result<(), HandlerError>>,
    {
        if let Some((mut raw, payload)) = decode::<T>(&delivery.data) {
            let job = Job {
                id: raw.id.clone(),
                tenant: raw.tenant.clone(),
                attempt: raw.attempt,
                payload,
            };
            match handler(job).await {
                Ok(()) => (),
                Err(HandlerError::Retry) if raw.attempt < MAX_ATTEMPTS => {
                    sleep(Duration::from_millis(200 * u64::from(raw.attempt))).await;
                    raw.attempt += 1;
                    let data = raw.encode()?;
                    send(
                        channel,
                        &self.broker.queue,
                        &data,
                        Some(&raw.id),
                        "arara.job",
                    )
                    .await?;
                }
                Err(_) => {
                    send(
                        channel,
                        &self.broker.dead,
                        &delivery.data,
                        Some(&raw.id),
                        "arara.failed",
                    )
                    .await?;
                }
            }
        } else {
            send(
                channel,
                &self.broker.dead,
                &delivery.data,
                None,
                "arara.invalid",
            )
            .await?;
        }
        // Não damos ACK se a republicação ficou incerta. O worker falha e o
        // RabbitMQ pode entregar a mensagem de novo após o fechamento do canal.
        bounded(async {
            if delivery.ack(Default::default()).await? {
                Ok(())
            } else {
                Err(JobError::Interrupted)
            }
        })
        .await
    }
}

#[cfg(test)]
mod tests;
