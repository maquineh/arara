# Distributed event bus

**English** · [Português (Brasil)](pt-BR/events.md) · [All guides](README.md)

The `events` feature uses Redis Pub/Sub to distribute notifications across replicas. Each process maintains an [EventHub](realtime.md) for WebSocket, SSE, and Rust subscriptions. Messages received from Redis flow into the hub and never return to the bus.

To retain events across disconnects and restarts, use the [persistent event bus](durable.md) with Kafka or RabbitMQ. You can combine the [outbox](outbox.md) for business events with Redis Pub/Sub for live UI updates.

## Test in two terminals

Use a development Redis instance. Configure the same server and prefix in both terminals.

```sh
export ARARA_EVENT_BUS_URL=redis://127.0.0.1:6379
export ARARA_EVENT_BUS_PREFIX=loja-dev
```

From the framework root, start the [consumer](../examples/events.rs) and wait for the readiness message.

```sh
cargo run --locked --no-default-features --features events --example events -- ouvir
```

In the second terminal, publish an order. The consumer should display `Pedido criado #42`.

```sh
cargo run --locked --no-default-features --features events --example events -- enviar
```

## Configuration and isolation

| Variable | Behavior |
| --- | --- |
| `ARARA_EVENT_BUS_URL` | Accepts `redis://` or `rediss://`. If unset, `EventBus::from_env` returns `Ok(None)`. The cache and rate limiter have separate settings. |
| `ARARA_EVENT_BUS_PREFIX` | The `serve` command uses the application name. `EventBus::from_env` uses `arara`. Choose a unique prefix for each application and environment. |

Each message uses a channel named `<prefix>:events:v1:<tenant>:<topic>`. Each of the three names accepts 1–128 ASCII letters, digits, periods, hyphens, or underscores. The 256 KiB limit applies to the entire JSON envelope. The hub receives only the `data` field. The `origin` field identifies the instance that already delivered the message locally.

Redis Pub/Sub shares channels across logical databases on the same server. Share a prefix only among trusted replicas with identical tenant mappings. Restrict credentials to channels under that prefix and grant permissions to publish, subscribe by pattern, and ping. Prefer `rediss://` between hosts. All replicas in the group can read and publish messages for every tenant in the group. The application handles user authentication.

## Use the bus on the server

Create one bus per shared hub and publish after the transaction commits. The constructor waits for Redis to confirm the subscription. Startup fails if you explicitly configure an unavailable server. This example uses `acme` as a tenant the application has already authorized.

```rust
use arara::{events::EventBus, realtime::EventHub};
use serde::{Serialize, Deserialize};

#[derive(Serialize, Deserialize)]
struct Pedido { id: u64 }

async fn exemplo() -> Result<(), Box<dyn std::error::Error>> {
    let hub = EventHub::from_env()?;
    let bus = EventBus::from_env(hub.clone()).await?
        .ok_or("configure ARARA_EVENT_BUS_URL")?;
    let mut eventos = bus.subscribe::<Pedido>("acme", "pedido.criado")?;
    bus.publish("acme", "pedido.criado", Pedido { id: 42 }).await?;
    let pedido = eventos.recv().await?;
    println!("Pedido {}", pedido.id);
    bus.shutdown().await;
    Ok(())
}
```

The `hub.router("pedido.criado")` method exposes `/events` and `/ws` for the same topic. Middleware must inject the authorized `StreamScope`. CRUD channels still require read access and, in multi-tenant mode, the role for the requested tenant. A ticket issued by replica A must be redeemed on replica A. Enable session affinity when clients use tickets.

## Failures and shutdown

- A valid publication reaches the local hub before the bus tries Redis. If Redis fails to respond within 500 ms or the connection fails, the method returns `EventError::Unavailable`. Remote delivery is uncertain. Retrying may duplicate events. A Redis acknowledgment does not guarantee that a client consumed the message.
- During an outage, the subscription reconnects with backoff ranging from 100 ms to 10 seconds. The bus sends a ping every 15 seconds. Redis retains no Pub/Sub history. Reload the state the user is authorized to see after reconnecting, receiving `RecvError::Lagged`, or detecting lost events. For work that requires acknowledgment, use [RabbitMQ jobs](jobs.md).
- `snapshot()` reports subscription status, confirmed publications, accepted remote events, transport failures, rejected envelopes, and reconnections. It excludes user data.
- `shutdown().await` stops the listener for all clones and prevents new publications on the bus. Dropping the last clone also cancels the listener. Existing subscriptions to the local hub remain independent.

## Verification

The integration tests use a disposable Redis instance. The reconnection test interrupts both connections of one replica through a local TCP proxy.

```sh
ARARA_REDIS_TEST_URL=redis://127.0.0.1:6379 \
  cargo test --locked -p arara --no-default-features --features events \
  --lib events::tests::redis_live -- --ignored
```

The [end-to-end test](../tests/distributed_e2e.py) opens four SSE connections to the generated API, alternates writes between two replicas, and verifies ten deliveries across two tenants. It uses Redis along with the same migrated schemas and test credentials as the [streaming test](../tests/streams_e2e.py).
