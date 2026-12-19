# Transactional outbox

**English** · [Português (Brasil)](pt-BR/outbox.md) · [All guides](README.md)

The outbox records a business change and its event in the same SQL transaction. If the process crashes after committing, another process can find the pending event. A successful HTTP response confirms the database write. Delivery to Kafka or RabbitMQ happens separately.

## Enable the outbox in CLI-generated APIs

The v0.9 CLI enables the `platform` feature by default in generated projects. Set `ARARA_OUTBOX=1` to activate the outbox. Configure the database and tenants as you would for [CRUD](cli.md). Reserve an exclusive deployment window for DDL, especially on Oracle, where creating objects can commit the transaction.

```sh
export ARARA_OUTBOX=1
cargo run -- plan
cargo run -- migrate
```

Review the plan before running the second command. Each schema gets the `arara_outbox` table, the `arara_outbox_due` index, and the `arara_inbox` receipt table. Migration commands run without broker access. Keep the option enabled on every replica that handles writes. The `serve` command refuses to start if table migrations are pending or no destination is configured.

```sh
export ARARA_DURABLE_BACKEND=rabbitmq
export ARARA_DURABLE_PREFIX=loja-prod
# Export ARARA_RABBITMQ_URL from your secret store.
cargo run -- serve
```

For Kafka, set `ARARA_DURABLE_BACKEND=kafka` and configure `ARARA_KAFKA_BROKERS`. See the [persistent event bus](durable.md) for credentials, groups, and topic creation. Use exactly the same broker, prefix, and groups in all processes serving the same set of outboxes. Drain or reconcile pending events before changing destinations.

Each CRUD create, update, and delete records an event for the tenant the application has already authorized. Single-tenant applications use `default`. An update that matches no record produces no event. The topic is the collection path without its leading slash. This example illustrates the distinction between the event ID and the resource ID.

```json
{
  "id": "5c0a57b2f791483da76f1c903fad1c56",
  "tenant": "acme",
  "topic": "produtos",
  "data": { "resource": "produtos", "event": "created", "id": 42 }
}
```

The `event` field contains `created`, `updated`, or `deleted`. Existing local, WebSocket, SSE, and [Redis Pub/Sub](events.md) channels still receive a change notification after commit without the event ID. The worker does not coordinate acknowledgments across those channels. Cache invalidation happens after the transaction.

## Use the outbox without the CLI

Enable `outbox` and either the `postgres` or `oracle` driver. The `Outbox::new(db, tenant, schema)` method accepts a previously authorized schema or `None`. Keep DDL separate from business operations.

```rust
use arara::{durable::Event, orm::{Database, Error}, outbox::Outbox};
use serde_json::json;

let fila = Outbox::new(db.clone(), "acme", Some("loja_a"))?;
// Run this in a dedicated migration step, outside the request handler.
fila.migrate().await?;
// In the request handler, use the same tx for every command.
fila.transaction(async |tx| {
    let salvo = tx.model::<Pedido>().create(&pedido).await?;
    let evento = Event::new("acme", "pedidos", json!({"id": salvo.id}))
        .map_err(|_| Error::Invalid("evento de pedido inválido"))?;
    fila.enqueue(tx, &evento).await
}).await?;
```

You can also pass `enqueue` an existing transaction on the same database and schema. Reuse the transaction you receive, including inside savepoints. If inserting the event fails, the current transaction level becomes invalid. PostgreSQL stores the envelope as JSONB. On Oracle 19c, the JSON mapping limits the entire envelope to 4,000 bytes. For large events, include a reference to the resource.

For continuous publishing, keep the value returned by `Dispatcher::spawn(vec![fila], bus.clone())?` until the server stops. Call `shutdown().await` on the dispatcher before shutting down the bus. In a separate process, `dispatch_once(&bus)` attempts to send one event. The `dispatch_with` method accepts a send function that must return success only after the transport confirms delivery.

## Recovery and duplicate events

1. The worker finds an eligible event using `FOR UPDATE SKIP LOCKED`, claims it for 30 seconds using the database clock, and commits the claim transaction. This frees the database connection during the broker call.
2. Publishing has a 15-second timeout. The worker commits the state change only if it still owns the same claim. A late confirmation can never overwrite the outcome of a newer claim.
3. Failed deliveries retry with the same ID. The delay starts at one second and doubles with each attempt up to 300 seconds. The 12th failure moves the event to `dead`. An invalid envelope goes straight to that state.
4. If the process crashes after broker confirmation and before the database update, it may publish the same event again. Events become eligible when claims expire. Concurrent processes and retries can change delivery order.

For changes to the consumer's database, use `fila.consume_once("estoque", &evento, async |tx| { ...; Ok(()) }).await?`. A unique key combines the tenant, consumer, and event ID. The first successful transaction records the receipt on the same connection as the business change. A duplicate returns `Ok(false)` and skips the change. The consumer can acknowledge the message in either success case. On error, the receipt rolls back and the broker can redeliver. Keep consumer names stable and never reuse an ID for another event. External operations, such as payment requests, require idempotency at the destination.

## Operations

| SQL code | Field in `snapshot()` | Meaning |
| --- | --- | --- |
| 0 | `pending` | Waiting for the first attempt or reactivated |
| 1 | `retrying` | Waiting for the next scheduled attempt after an error |
| 2 | `published` | Publisher confirmation recorded |
| 3 | `dead` | Operator intervention required |
| 4 | `delivering` | Active claim or expired claim awaiting recovery |

[Arara Admin](admin.md) aggregates results across configured tenants. After fixing the cause of the failures, an operator with both the `arara:admin:write` and `arara:outbox:retry` client roles can confirm a retry in the dashboard. The action calls `POST /admin/api/outbox/retry` with the `X-Arara-Confirm: retry-dead` header and invokes `Dispatcher::retry_dead` across all tenants, preserving event IDs. Each schema updates independently. To retry for a single tenant in your own code, use `Outbox::retry_dead`. Retrying outbox events is independent of the consumer's dead-letter queue.

Records and receipts remain in the database until you remove them. Set retention according to the longest possible redelivery window and your audit requirements. Deleting a receipt too soon can allow an old message to repeat a business operation. Keep secrets and personal data out of events.

## Run the demo

The [example](../examples/outbox.rs) uses a disposable PostgreSQL database. Configure the connection and broker. The example uses the `default` group and supports both transports.

```sh
export ARARA_DURABLE_GROUPS=default
export ARARA_DURABLE_PREFIX=demo-outbox
cargo build --locked --no-default-features --features outbox,postgres --example outbox
demo=./target/debug/examples/outbox
"$demo" plan
"$demo" migrate
"$demo" create
"$demo" status
"$demo" dispatch
"$demo" consume
"$demo" status
```

The `create` command writes the order without connecting to the broker. To test recovery, run `dispatch` while the test broker is offline. Check `status` for `retrying`. Restore the connection and repeat `dispatch` after the retry delay. The `consume` command processes one event and writes a reservation using a receipt to prevent duplicates.

The tests use temporary PostgreSQL schemas. Configure `ARARA_POSTGRES_URL` and the required TLS parameters for a test database where the user can create schemas.

```sh
cargo test --locked -p arara --no-default-features --features outbox --lib outbox::
cargo test --locked -p arara --no-default-features --features outbox,postgres --test outbox -- --ignored
```
