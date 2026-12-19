# RabbitMQ jobs

**English** · [Português (Brasil)](pt-BR/jobs.md) · [All guides](README.md)

Enable Arara's `jobs` feature to publish asynchronous jobs and run them in a separate process. Projects created with `arara new` include the [receipt example](../examples/jobs.rs). The worker checks the order ID and reports that it processed the job. Implement receipt generation in the handler before using the example in production.

## Test with a broker

Set the same environment variables on the producer and worker.

| Variable | Value |
| --- | --- |
| `ARARA_RABBITMQ_URL` | AMQP 0-9-1 URL with a percent-encoded virtual host. A local example with placeholder credentials is `amqp://usuario:senha@127.0.0.1:5672/%2f` |
| `ARARA_RABBITMQ_QUEUE` | Queue name, such as `loja.recibos.v1`. The library defaults to `arara.jobs` |

Use a test virtual host with permissions to declare queues, consume messages, and publish. On an external network, use `amqps://` with native TLS, a trusted certificate chain, and a certificate valid for the server's hostname. Supply credentials through your secret manager. Keep message bodies and connection URLs out of logs and avoid detailed driver tracing with real data.

Start the worker in the first terminal.

```sh
cargo run --features jobs --example jobs -- work
```

Publish the sample job in the second terminal. Check that both terminals display the same ID.

```sh
cargo run --features jobs --example jobs -- publish loja_a 42
```

If you use the generated project's Compose file and have set the variables described in its README, you can also use the `jobs` profile.

```sh
docker compose --profile jobs up -d worker
docker compose --profile jobs run --rm worker publish loja_a 42
docker compose --profile jobs logs worker
```

## Publish from a service

The queue is typed. The producer requires `Serialize` for the message body and the worker requires `DeserializeOwned`. Use a separate queue for each job contract. Create the queue once at startup with `JobQueue::<GerarRecibo>::from_env().await?`. Register the instance with `app.service(queue)` and extract `Inject<JobQueue<GerarRecibo>>` in the controller. All clones share a connection. This example assumes the application has already authorized the order for the correct tenant.

```rust
use arara::{Inject, jobs::{JobError, JobQueue}};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GerarRecibo {
    pedido_id: i64,
}

async fn enfileirar(
    queue: Inject<JobQueue<GerarRecibo>>,
    tenant: &str,
    pedido_id: i64,
) -> Result<(), JobError> {
    let id = format!("recibo-{pedido_id}");
    queue.publish_with_id(&id, tenant, GerarRecibo { pedido_id }).await
}
```

The JSON contract contains `id`, `tenant`, `attempt`, and `payload`. The envelope can be up to 1 MiB. The queue name, ID, and tenant accept 1–128 bytes consisting of ASCII letters, digits, periods, hyphens, and underscores. The main queue name must neither start with `amq.` nor end in `.dead`. The `publish` method generates a random ID. If the outcome of a publication is uncertain, retry with `publish_with_id` and the same operation key.

**The producer supplies the tenant context.** Derive it from the authorized identity in the API. In the consumer, allow only known tenants, check authorization for the operation, and resolve the schema through a trusted mapping. Never use the message field directly in SQL. A shared queue assumes that all producers have permission to publish for that set of tenants. For broker-level isolation, use separate virtual hosts, credentials, and permissions.

## Delivery, failures, and shutdown

The connection declares two durable queues, the main queue and a dead-letter queue with the suffix `.dead`. Publications use persistent messages, the `mandatory` flag, and publisher confirms. If the broker returns a message because it has no route, the publisher receives `JobError::Unconfirmed`. A publisher confirm indicates that the broker accepted the message. The application tracks the job outcome.

Each worker uses a channel with a prefetch count of 1. Run more processes to increase parallelism. The worker classifies each delivery before sending an ACK.

| Handler result | Next action |
| --- | --- |
| `Ok(())` | Acknowledge the message |
| `Err(HandlerError::Retry)` | Wait 200 ms after the first failure and 400 ms after the second. Republish to the main queue with the same ID and tenant and increment `attempt` |
| Third failure or `Err(HandlerError::Reject)` | Forward the original envelope for that attempt to `.dead` as `arara.failed` |
| Invalid JSON or incompatible type | Send the original bytes to `.dead` as `arara.invalid` without calling the handler |

The worker acknowledges the original delivery only after the broker confirms republication. If the transfer fails, the worker closes the channel and returns an error. Use a supervisor to restart the worker after the broker recovers. Consumption does not reconnect automatically. Connecting and publishing each have a ten-second timeout. Set separate application deadlines for business operations. The `work` method waits for the current handler to finish before acting on a shutdown signal. The example accepts Ctrl+C and, on Unix, SIGTERM. Stop workers before calling `close`, which closes the connection for all clones.

**Deliveries can repeat.** A crash after a business operation but before the ACK can cause redelivery of the same attempt. Make consumption idempotent, for example by storing `(tenant, id)` under a unique constraint in the same transaction as the change. The three-attempt limit applies to `Retry` results from the handler. Connection loss can cause additional redeliveries. To coordinate SQL and publishing, write to an outbox in the SQL transaction and publish from there. The module does not implement distributed transactions.

## Reproduce the test

Set `ARARA_RABBITMQ_TEST_URL` to a disposable virtual host and run the commands from the framework root. The test creates and removes randomly named queues, simulates a missing dead-letter route, and checks redelivery.

```sh
cargo test --locked -p arara --no-default-features --features jobs --lib jobs::
cargo test --locked -p arara --no-default-features --features jobs --lib rabbitmq_live -- --ignored
```

See RabbitMQ's documentation on [publisher confirms and consumer acknowledgments](https://www.rabbitmq.com/docs/confirms) and [reliability](https://www.rabbitmq.com/docs/reliability).
