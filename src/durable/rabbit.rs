//! Publish serializado por canal. Uma confirmação ambígua descarta a sessão.
use super::{Error, Result, bounded};
use futures_util::StreamExt;
use lapin::{
    BasicProperties, Channel, Connection, ConnectionProperties, Consumer,
    message::Delivery,
    options::{BasicPublishOptions, QueueDeclareOptions},
    publisher_confirm::Confirmation,
    types::FieldTable,
};
use tokio::sync::Mutex;

pub(super) struct Rabbit {
    url: String,
    publisher: Mutex<Option<(Connection, Channel)>>,
}

pub(super) struct Reader {
    connection: Connection,
    consumer: Consumer,
}

impl From<lapin::Error> for Error {
    fn from(_: lapin::Error) -> Self {
        Self::Broker
    }
}

impl Rabbit {
    pub(super) fn new(url: &str) -> Result<Self> {
        let parsed = url::Url::parse(url).map_err(|_| Error::Configuration)?;
        if !matches!(parsed.scheme(), "amqp" | "amqps")
            || parsed.host().is_none()
            || parsed.port() == Some(0)
            || parsed.fragment().is_some()
            || url.contains(char::is_whitespace)
        {
            return Err(Error::Configuration);
        }
        Ok(Self {
            url: url.to_owned(),
            publisher: Mutex::default(),
        })
    }

    async fn session(&self) -> Result<(Connection, Channel)> {
        let options = ConnectionProperties::default()
            .with_executor(tokio_executor_trait::Tokio::current())
            .with_reactor(async_reactor_trait::AsyncIo);
        let conn = Connection::connect(&self.url, options).await?;
        let channel = conn.create_channel().await?;
        Ok((conn, channel))
    }

    async fn declare(channel: &Channel, name: &str) -> Result<()> {
        channel
            .queue_declare(
                name,
                QueueDeclareOptions {
                    durable: true,
                    ..Default::default()
                },
                FieldTable::default(),
            )
            .await?;
        Ok(())
    }

    pub(super) async fn send(&self, targets: &[String], key: &str, data: &[u8]) -> Result<()> {
        let mut slot = self.publisher.lock().await;
        let (conn, channel) = match slot.take() {
            Some((conn, ch)) if conn.status().connected() && ch.status().connected() => (conn, ch),
            _ => {
                let session = self.session().await?;
                session.1.confirm_select(Default::default()).await?;
                session
            }
        };
        let props = BasicProperties::default()
            .with_delivery_mode(2)
            .with_content_type("application/json".into())
            .with_message_id(key.into());
        for target in targets {
            Self::declare(&channel, target).await?;
            let result = channel
                .basic_publish(
                    "",
                    target,
                    BasicPublishOptions {
                        mandatory: true,
                        ..Default::default()
                    },
                    data,
                    props.clone(),
                )
                .await?
                .await?;
            if !matches!(result, Confirmation::Ack(None)) {
                return Err(Error::Unconfirmed);
            }
        }
        *slot = Some((conn, channel));
        Ok(())
    }

    pub(super) async fn reader(&self, name: &str) -> Result<Reader> {
        let (connection, channel) = self.session().await?;
        Self::declare(&channel, name).await?;
        channel.basic_qos(1, Default::default()).await?;
        let consumer = channel
            .basic_consume(name, "", Default::default(), FieldTable::default())
            .await?;
        Ok(Reader {
            connection,
            consumer,
        })
    }

    pub(super) async fn shutdown(&self) -> Result<()> {
        if let Some((conn, _)) = self.publisher.lock().await.take()
            && conn.status().connected()
        {
            conn.close(200, "OK").await?;
        }
        Ok(())
    }
}

impl Reader {
    pub(super) async fn recv(&mut self) -> Result<Delivery> {
        self.consumer
            .next()
            .await
            .ok_or(Error::Broker)?
            .map_err(Into::into)
    }

    pub(super) async fn close(self) -> Result<()> {
        bounded(async {
            self.connection.close(200, "OK").await?;
            Ok(())
        })
        .await
    }
}
