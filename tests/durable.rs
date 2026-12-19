#![cfg(feature = "durable")]

use arara::durable::{DurableBus, Error, Event, HandlerError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{env, time::Duration};
use tokio::{sync::Notify, time::timeout};

#[test]
fn envelope_keeps_the_same_id_and_checks_size_and_type() {
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Order {
        id: u32,
    }
    let order = Order { id: 42 };
    let event = Event::typed("acme", "orders.created", &order).unwrap();
    assert_eq!(event.payload::<Order>().unwrap(), order);
    assert_eq!(event.payload::<String>().unwrap_err(), Error::InvalidEvent);
    let decoded: Event = serde_json::from_slice(&serde_json::to_vec(&event).unwrap()).unwrap();
    assert_eq!(event, decoded);
    assert_eq!(
        Event::new("acme", "*", json!(null)).unwrap_err(),
        Error::InvalidEvent
    );
    assert_eq!(
        Event::new("acme:foo", "orders", json!("bad")).unwrap_err(),
        Error::InvalidEvent
    );
    assert_eq!(
        Event::new("acme", "orders", json!("x".repeat(256 * 1024))).unwrap_err(),
        Error::InvalidEvent
    );
    let mut bad = event;
    bad.id.clear();
    assert_eq!(bad.validate(), Err(Error::InvalidEvent));
}

#[test]
fn rejects_credentials_and_names_that_can_escape_their_namespace() {
    for endpoint in [
        "amqp://",
        "https://user:password@test.invalid",
        "amqp://localhost/#secret",
    ] {
        assert_eq!(
            DurableBus::rabbitmq(endpoint, "a", &["audit"]).err(),
            Some(Error::Configuration)
        );
    }
    for brokers in [
        "user:password@test:9092",
        "127.0.0.1:0",
        "test:9092,",
        "test:9092/path",
        "test",
    ] {
        assert_eq!(
            DurableBus::kafka(brokers, "a", &["audit"], true, None).err(),
            Some(Error::Configuration)
        );
    }
    assert_eq!(
        DurableBus::kafka(
            "localhost:9092",
            "a",
            &["audit"],
            false,
            Some(("u", "secret"))
        )
        .err(),
        Some(Error::Configuration)
    );
    for groups in [&[][..], &["duplicate", "duplicate"], &["#"]] {
        assert_eq!(
            DurableBus::rabbitmq("amqp://localhost", "a", groups).err(),
            Some(Error::Configuration)
        );
    }
}

#[tokio::test]
async fn isolated_physical_names_and_shared_shutdown() {
    let bus = DurableBus::rabbitmq("amqp://localhost", "testing", &["audit", "work"]).unwrap();
    let a = bus.destination("a.b", "c", "audit").unwrap();
    let b = bus.destination("a", "b.c", "audit").unwrap();
    assert_ne!(a, b);
    assert_ne!(a, bus.destination("a.b", "c", "work").unwrap());
    assert_ne!(a, bus.dead_destination("a.b", "c", "audit").unwrap());
    assert_eq!(
        bus.destination("a.b", "c", "other"),
        Err(Error::Configuration)
    );
    assert_eq!(bus.snapshot().published, 0);
    let clone = bus.clone();
    bus.shutdown().await.unwrap();
    assert!(clone.snapshot().closed);
    let event = Event::new("a.b", "c", json!(1)).unwrap();
    assert_eq!(clone.publish(&event).await, Err(Error::Closed));
}

async fn once(bus: &DurableBus, group: &str, expected: &Event, action: Result<(), HandlerError>) {
    let done = Notify::new();
    let mut seen = 0;
    let result = timeout(
        Duration::from_secs(25),
        bus.consume(
            &expected.tenant,
            &expected.topic,
            group,
            |event| {
                assert_eq!(event, *expected);
                seen += 1;
                done.notify_one();
                async move { action }
            },
            done.notified(),
        ),
    )
    .await
    .expect("o broker não entregou no prazo");
    assert_eq!(seen, 1);
    assert_eq!(
        result,
        if action == Err(HandlerError::Retry) {
            Err(Error::Retry)
        } else {
            Ok(())
        }
    );
}

async fn exercise(connect: impl Fn() -> DurableBus) -> (String, Event) {
    let producer = connect();
    let e = Event::new("acme", "orders", json!({"total":42})).unwrap();
    let other = Event::new("bravo", "orders", json!({"total":123})).unwrap();
    producer.publish(&other).await.unwrap();
    producer.publish(&e).await.unwrap();
    assert_eq!(producer.snapshot().published, 2);
    producer.shutdown().await.unwrap();
    drop(producer);
    // Duas cópias independentes. O primeiro consumidor reinicia sem confirmar.
    let first = connect();
    once(&first, "billing", &e, Err(HandlerError::Retry)).await;
    assert_eq!(first.snapshot().retried, 1);
    first.shutdown().await.unwrap();
    drop(first);

    let worker = connect();
    once(&worker, "billing", &e, Ok(())).await;
    once(&worker, "audit", &e, Ok(())).await;
    once(&worker, "billing", &other, Ok(())).await;
    let rejected = Event::new("acme", "orders", json!(false)).unwrap();
    worker.publish(&rejected).await.unwrap();
    once(&worker, "billing", &rejected, Err(HandlerError::Reject)).await;
    let next = Event::new("acme", "orders", json!(123)).unwrap();
    worker.publish(&next).await.unwrap();
    once(&worker, "billing", &next, Ok(())).await;
    let snapshot = worker.snapshot();
    assert_eq!(
        (snapshot.consumed, snapshot.rejected, snapshot.failures),
        (4, 1, 0)
    );
    let dead = worker
        .dead_destination("acme", "orders", "billing")
        .unwrap();
    worker.shutdown().await.unwrap();
    (dead, rejected)
}

#[tokio::test]
#[ignore = "requer ARARA_RABBITMQ_TEST_URL em vhost descartável"]
async fn rabbitmq_live_persistence_redelivery_group_isolation_and_dead_letter() {
    use lapin::{Connection, ConnectionProperties};
    let url = env::var("ARARA_RABBITMQ_TEST_URL").unwrap();
    let prefix = format!("test{:032x}", rand::random::<u128>());
    let (dead, rejected) =
        exercise(|| DurableBus::rabbitmq(&url, &prefix, &["billing", "audit"]).unwrap()).await;
    let opts = ConnectionProperties::default()
        .with_executor(tokio_executor_trait::Tokio::current())
        .with_reactor(async_reactor_trait::AsyncIo);
    let conn = Connection::connect(&url, opts).await.unwrap();
    let channel = conn.create_channel().await.unwrap();
    let message = channel
        .basic_get(&dead, Default::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(*message.properties.delivery_mode(), Some(2));
    assert_eq!(
        serde_json::from_slice::<Event>(&message.data).unwrap(),
        rejected
    );
    message.ack(Default::default()).await.unwrap();
    conn.close(200, "ok").await.unwrap();
}

#[tokio::test]
#[ignore = "requer ARARA_KAFKA_TEST_BROKERS com tópicos descartáveis e criação automática"]
async fn kafka_live_persistence_redelivery_group_isolation_and_dead_letter() {
    use rdkafka::{
        ClientConfig, Message,
        consumer::{Consumer, StreamConsumer},
    };
    let brokers = env::var("ARARA_KAFKA_TEST_BROKERS").unwrap();
    let prefix = format!("test{:032x}", rand::random::<u128>());
    let (dead, rejected) = exercise(|| {
        DurableBus::kafka(&brokers, &prefix, &["billing", "audit"], false, None).unwrap()
    })
    .await;
    let reader: StreamConsumer = ClientConfig::new()
        .set("bootstrap.servers", &brokers)
        .set("group.id", &prefix)
        .set("auto.offset.reset", "earliest")
        .create()
        .unwrap();
    reader.subscribe(&[&dead]).unwrap();
    let message = timeout(Duration::from_secs(20), reader.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Event>(message.payload().unwrap()).unwrap(),
        rejected
    );
}
