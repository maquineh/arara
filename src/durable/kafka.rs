//! O commit do próximo offset é síncrono, fora da thread assíncrona.
use super::{Error, Result, bounded};
use rdkafka::{
    ClientConfig, Message, Offset, TopicPartitionList,
    consumer::{CommitMode, Consumer, StreamConsumer},
    producer::{FutureProducer, FutureRecord, Producer},
};
use std::{sync::Arc, time::Duration};
use tokio::task::spawn_blocking;

pub(super) struct Kafka {
    config: ClientConfig,
    producer: FutureProducer,
}

pub(super) struct Reader {
    consumer: Arc<StreamConsumer>,
    topic: String,
}

pub(super) struct Record {
    pub(super) data: Vec<u8>,
    partition: i32,
    offset: i64,
}

impl From<rdkafka::error::KafkaError> for Error {
    fn from(_: rdkafka::error::KafkaError) -> Self {
        Self::Broker
    }
}

fn valid_broker(value: &str) -> bool {
    let Some((host, port)) = value.rsplit_once(':') else {
        return false;
    };
    if !port.parse::<u16>().is_ok_and(|port| port > 0) || !port.bytes().all(|c| c.is_ascii_digit())
    {
        return false;
    }
    if let Some(v6) = host.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        return v6.parse::<std::net::Ipv6Addr>().is_ok();
    }
    (1..=253).contains(&host.len())
        && host.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

impl Kafka {
    pub(super) fn new(brokers: &str, tls: bool, auth: Option<(&str, &str)>) -> Result<Self> {
        if brokers.len() > 4096 || !brokers.split(',').all(valid_broker) {
            return Err(Error::Configuration);
        }
        let mut config = ClientConfig::new();
        config
            .set("bootstrap.servers", brokers)
            .set("socket.timeout.ms", "5000");
        if let Some((user, password)) = auth {
            if !tls
                || user.is_empty()
                || password.is_empty()
                || user.contains('\0')
                || password.contains('\0')
            {
                return Err(Error::Configuration);
            }
            config
                .set("security.protocol", "SASL_SSL")
                .set("sasl.mechanisms", "SCRAM-SHA-512")
                .set("sasl.username", user)
                .set("sasl.password", password);
        } else {
            config.set("security.protocol", if tls { "SSL" } else { "PLAINTEXT" });
        }
        let producer = config
            .clone()
            .set("enable.idempotence", "true")
            .set("acks", "all")
            .set("queue.buffering.max.kbytes", "32768")
            .set("message.timeout.ms", "7500")
            .create()
            .map_err(|_| Error::Configuration)?;
        Ok(Self { config, producer })
    }

    pub(super) async fn send(&self, name: &str, key: &str, data: &[u8]) -> Result<()> {
        let record = FutureRecord::to(name).payload(data).key(key);
        self.producer
            .send(record, Duration::from_millis(500))
            .await
            .map_err(|_| Error::Unconfirmed)?;
        Ok(())
    }

    pub(super) fn reader(&self, topic: &str, group: &str) -> Result<Reader> {
        let consumer: StreamConsumer = self
            .config
            .clone()
            .set("group.id", group)
            .set("enable.auto.commit", "false")
            .set("enable.auto.offset.store", "false")
            .set("auto.offset.reset", "earliest")
            .set("isolation.level", "read_committed")
            .set("session.timeout.ms", "10000")
            .set("allow.auto.create.topics", "true")
            .create()?;
        consumer.subscribe(&[topic])?;
        Ok(Reader {
            consumer: Arc::new(consumer),
            topic: topic.to_owned(),
        })
    }

    pub(super) async fn shutdown(&self) -> Result<()> {
        let producer = self.producer.clone();
        spawn_blocking(move || producer.flush(Duration::from_secs(5)))
            .await
            .map_err(|_| Error::Broker)??;
        Ok(())
    }
}

impl Reader {
    pub(super) async fn recv(&self) -> Result<Record> {
        let msg = self.consumer.recv().await?;
        if msg.topic() != self.topic || msg.offset() < 0 {
            return Err(Error::Broker);
        }
        Ok(Record {
            data: msg.payload().unwrap_or_default().to_vec(),
            partition: msg.partition(),
            offset: msg.offset(),
        })
    }
    pub(super) async fn ack(&self, record: &Record) -> Result<()> {
        let mut offsets = TopicPartitionList::new();
        let next = record.offset.checked_add(1).ok_or(Error::Broker)?;
        offsets.add_partition_offset(&self.topic, record.partition, Offset::Offset(next))?;
        let c = self.consumer.clone();
        bounded(async {
            spawn_blocking(move || c.commit(&offsets, CommitMode::Sync))
                .await
                .map_err(|_| Error::Broker)??;
            Ok(())
        })
        .await
    }
    pub(super) async fn close(self) -> Result<()> {
        bounded(async {
            spawn_blocking(move || drop(self))
                .await
                .map_err(|_| Error::Broker)
        })
        .await
    }
}
