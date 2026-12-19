# Persistent event bus with Kafka or RabbitMQ

**English** · [Português (Brasil)](pt-BR/durable.md) · [All guides](README.md)

The `durable` feature provides `arara::durable::DurableBus`. Each bus uses one broker. Messages can arrive more than once, so record the business effect and the deduplication key in the same transaction. The [transactional outbox](outbox.md) provides `Outbox::consume_once` for this purpose. For transient WebSocket and SSE messages, use the [Redis bridge](events.md).

## Run in development

Use a disposable broker. To build the feature on Linux, install C and C++ compilers, Make, pkg-config, and the OpenSSL and zlib development packages. The `rdkafka-sys` crate builds librdkafka from source. The v0.9 CLI enables the `platform` feature by default and includes the [example](../examples/durable.rs).

**RabbitMQ** requires a virtual host where the account can declare durable queues, publish, and consume. Set the URL through an environment variable. In the local example, the guest account is restricted to loopback.

```sh
export ARARA_DURABLE_BACKEND=rabbitmq
export ARARA_RABBITMQ_URL='amqp://guest:guest@127.0.0.1:5672/%2f'
```

**Kafka** requires a cluster reachable at the addresses advertised by the brokers. Allow automatic topic creation for this local test. In production, provision topics and permissions in advance.

```sh
export ARARA_DURABLE_BACKEND=kafka
export ARARA_KAFKA_BROKERS=127.0.0.1:9092
export ARARA_KAFKA_TLS=0
```

After setting either group of variables, run the following commands from the framework root. The producer exits before either consumer starts reading. Each consumer reads one copy, acknowledges processing, and exits. Both return the same ID without printing the event body.

```sh
export ARARA_DURABLE_PREFIX=loja-dev
export ARARA_DURABLE_GROUPS=faturamento,auditoria
cargo run --locked --no-default-features --features durable --example durable -- enviar acme pedidos
cargo run --locked --no-default-features --features durable --example durable -- receber acme pedidos faturamento
cargo run --locked --no-default-features --features durable --example durable -- receber acme pedidos auditoria
```

In an application created with `arara new`, run `cargo run --example durable -- enviar acme pedidos` and use the same command with `receber` to consume. For CRUD notifications, use the same prefix as the API, the authorized tenant, and the collection name, such as `produtos`. Single-tenant applications use `default` as the tenant.

## Configuration

| Variable | Behavior |
| --- | --- |
| `ARARA_DURABLE_BACKEND` | `kafka` or `rabbitmq`. Leave unset to disable the bus |
| `ARARA_DURABLE_PREFIX` | Unique prefix per application and environment. `DurableBus::from_env()` defaults to `arara`. The `serve` command calls `from_env_for` with the project name |
| `ARARA_DURABLE_GROUPS` | 1–32 distinct groups separated by commas. Defaults to `default`. Configure the same groups on producers and consumer replicas |
| `ARARA_RABBITMQ_URL` | `amqp://` or `amqps://` URL with a virtual host. Use AMQPS outside local tests |
| `ARARA_KAFKA_BROKERS` | Comma-separated addresses in `host:port,host:port` form. Enclose IPv6 addresses in brackets. Omit credentials |
| `ARARA_KAFKA_TLS` | Defaults to `1`. Reserve `0` for isolated tests without authentication |
| `ARARA_KAFKA_USERNAME` and `ARARA_KAFKA_PASSWORD` | Together these enable SASL/SCRAM-SHA-512. Requires TLS and both values |
| `ARARA_OUTBOX` | Set to `1` to record CRUD events transactionally. Requires migrations and a broker configured for `serve` |

The constructor validates the configuration without waiting for the broker to become available. During an outage, the API can still accept transactions and keep pending events in the database. Enabling the bus alone registers `Inject<DurableBus>` and counters in Admin. To publish CRUD events automatically, enable the outbox as well. Use separate secrets for each environment and limit credentials to the resources they need.

## Publish and consume

```rust
use arara::durable::{DurableBus, Event, HandlerError};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Pedido { numero: u64 }

async fn exemplo(bus: &DurableBus) -> Result<(), arara::durable::Error> {
    let pedido = Event::typed("acme", "pedidos", Pedido { numero: 42 })?;
    bus.publish(&pedido).await?;
    bus.consume(
        "acme", "pedidos", "faturamento",
        |event| async move {
            let pedido: Pedido = event.payload().map_err(|_| HandlerError::Reject)?;
            if pedido.numero == 0 {
                return Err(HandlerError::Reject);
            }
            // Replace this with an idempotent database operation before returning Ok.
            Ok(())
        },
        async { let _ = tokio::signal::ctrl_c().await; },
    ).await
}
```

`Event::new` accepts a `serde_json::Value`. `Event::typed` serializes a Rust type. The JSON envelope contains `id`, `tenant`, `topic`, and `data` and has a 256 KiB limit. IDs, tenants, topics, and groups accept 1–128 ASCII letters, digits, periods, hyphens, or underscores. The prefix accepts up to 64 characters and must start with a letter or digit. The `amq.` namespace and the `amq` prefix are reserved.

The application authorizes the tenant before publishing and selects consumer scopes from trusted configuration. The consumer checks the tenant and topic in the envelope before calling the handler. Physical names separate routes. Broker ACLs enforce access control.

| Handler result | Effect |
| --- | --- |
| `Ok(())` | Acknowledges the RabbitMQ message or commits the next offset for the Kafka partition |
| `Err(HandlerError::Retry)` | Stops consumption with `Error::Retry` without acknowledging or committing. Restart the consumer with backoff for redelivery |
| `Err(HandlerError::Reject)` | Waits for confirmation that the group's dead-letter destination received a copy before acknowledging the original |

Invalid events also go to the dead-letter destination. If the copy fails, the original remains unacknowledged. A call to `consume` handles one event at a time and finishes the current delivery when the stop signal arrives. Set handler deadlines shorter than Kafka's maximum poll interval. Supervise the process or restart consumption on error. At service shutdown, signal a stop, wait for the tasks, then call `bus.shutdown().await`.

## Persistence, retention, and physical destinations

- **RabbitMQ** declares a durable queue for each tenant, topic, and group combination. It publishes with `delivery_mode=2` and `mandatory=true` and requires an ACK with no returned message for every group. Configured queues receive messages even without active consumers. A new group receives subsequent publications. Removing a group leaves its queue and existing messages intact. If only some queues confirm before a failure, resending may create duplicates.
- **Kafka** publishes once per event with `acks=all`, producer idempotence, and the event ID as the key. Each group consumes the same topic with explicit commits. New groups start at the earliest available offset. Events outside the retention window can be lost. Configure partitioning, replication, retention, and the minimum number of in-sync replicas on the cluster. Ordering applies within a partition only.
- **Publisher confirmation** means the broker accepted the data under the configured conditions. The consumer may still have work to do. The publish timeout is ten seconds. After a timeout or disconnect, retry with the same ID. The database and broker offer no joint guarantee of exactly-once effects.
- **Counters** from `snapshot()` are local to the process. They track events published and consumed, failures, retries, rejections, and shutdown status. Consult broker metrics for queue depth and per-partition lag.

For provisioning, call `bus.destination(tenant, topic, group)?` and `bus.dead_destination(tenant, topic, group)?`. The base name is `<prefix>.events.v1.<digest>`. The digest is the lowercase hexadecimal SHA-256 hash of the ASCII string `tenant:topic:group`. Colons separate the fields unambiguously. The RabbitMQ queue and Kafka group ID use the full digest. The Kafka topic uses the digest of `tenant:topic:` with an empty last field so groups share the log. Each group's dead-letter destination uses the full digest and the suffix `.dead`.

## Integration tests

Use either a disposable Kafka cluster on a test network with TLS off and automatic topic creation enabled, or a disposable RabbitMQ virtual host. The tests leave queues and topics with random prefixes in place. Set `ARARA_KAFKA_TEST_BROKERS` or `ARARA_RABBITMQ_TEST_URL` for the command you run.

```sh
cargo test --locked -p arara --no-default-features --features durable --test durable
cargo test --locked -p arara --no-default-features --features durable --test durable -- --ignored kafka_live
cargo test --locked -p arara --no-default-features --features durable --test durable -- --ignored rabbitmq_live
```

The [tests](../tests/durable.rs) publish before any consumer starts, close the producer, interrupt consumption before acknowledgment, and verify that another client receives the same ID. They also verify independent groups, two tenants, and the contents of the actual dead-letter destination.
