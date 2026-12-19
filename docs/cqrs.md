# CQRS and event sourcing

**English** · [Português (Brasil)](pt-BR/cqrs.md) · [All guides](README.md)

The `arara::cqrs` module separates decisions made by an aggregate from queries against a read model. Each stream belongs to one tenant and records events in ascending version order. For example, the aggregate can reject the command `Reservar(5)` if there is too little stock. The event `Reserva { quantidade: 5 }` records a decision the aggregate has already made. Replaying the event restores its effect on the stock balance.

## Test with PostgreSQL

Configure an empty development database using the [connection variables](bancos.md). From the framework root, run the [inventory example](../examples/cqrs.rs). It uses tenant `loja` and stream `produto-42`. Each invocation starts a separate process and uses the same history in the database.

```sh
estoque() {
  cargo run --locked --no-default-features --features cqrs,postgres --example cqrs -- "$@"
}
estoque plan
```

Review the plan before applying changes. The two arguments to `entrada` and `reserva` are the expected version and the quantity, in that order.

```sh
estoque migrate
estoque entrada 0 12
estoque reserva 1 5
estoque consulta
estoque projetar
estoque entrada 2 4
estoque consulta
estoque reconstruir
estoque historico
```

| Step | Expected result |
| --- | --- |
| Receive 12 units and reserve 5 | Version 2, with 7 units available |
| First query | `None` because the projection does not exist yet |
| `projetar` | 12 received, 5 reserved, checkpoint at version 2 |
| Receive 4 more units and query again | The balance increases to 11. The query still shows version 2 |
| `reconstruir` | 16 received, 5 reserved, checkpoint at version 3 |
| `historico` | All three events in order, without running the commands again |

Try `estoque reserva 3 12` to see the aggregate reject a reservation for insufficient stock. Use `estoque entrada 1 1` to trigger a version conflict. The stream stays at version 3 after both calls.

## Enable CQRS in a generated project

The [CLI](cli.md) includes `cqrs` in the `platform` feature. Set `ARARA_EVENT_STORE=1` for `plan`, `migrate`, and `serve`. Review the migrations for each schema and run the application with your chosen [PostgreSQL or Oracle](bancos.md) driver.

```sh
export ARARA_EVENT_STORE=1
cargo run -- plan
# Review the SQL before applying it.
cargo run -- migrate
cargo run -- serve
```

The integration registers `Inject<EventStores>` for application handlers. In single-tenant mode, it also registers `Inject<EventStore>` for `default`. With [multi-tenancy](tenants.md), first validate the token and the role required for the operation. Resolve the tenant with `Tenants::resolve`, then call `stores.get(tenant.id())`. The registry selects a known configuration. Permission checks remain the application's responsibility.

For a standalone server, enable `cqrs,postgres` or `cqrs,oracle` and create the store with `EventStore::new(db.clone(), "acme", Some("loja_a"))?` using an authorized schema. Pass `None` to use the default schema. Run `plan().await?` and `migrate().await?` separately from normal startup. Oracle DDL can implicitly commit the transaction.

| Table | Contents | Application access |
| --- | --- | --- |
| `arara_streams` | Latest version of each stream | Read, insert, and conditional update |
| `arara_events` | ID, tenant, stream, version, timestamp, and JSON event | Read and insert |
| `arara_views` | Projection name, state, and last applied version | Read, insert, and conditional update |

Separate deployment privileges from application privileges. To enforce immutable history in the database, grant the runtime user only `SELECT` and `INSERT` on `arara_events`. Enabling the feature sets up storage and dependency injection. Each application defines its commands and projections. Generated CRUD endpoints keep their own persistence model.

## Write events, update projections, and query state

Implement `Aggregate` and provide the initial state through `Default`. The `decide` method receives a command and returns events or `Error::Rejected`. The `apply` method updates state from a confirmed event. Keep both functions deterministic. Store values calculated at decision time, such as a price or rate, in the event. A rebuild must use the original values even if the price list has changed.

This snippet uses types from the inventory example.

```rust
let fluxo = "produto-42";
let confirmado = store.execute::<Estoque>(fluxo, 0, Comando::Receber(12)).await?;
assert_eq!(confirmado.version, 1);

let saldo = store.load::<Estoque>(fluxo).await?;
assert_eq!(saldo.state.saldo, 12);

let atualizado = store.project::<Resumo>(fluxo).await?;
let consulta = store.query::<Resumo>(fluxo).await?.unwrap();
assert_eq!(consulta.version, atualizado.version);
```

- `execute` reads a stable version of the history, rehydrates the aggregate, and validates new events before writing them. Reserve `append` for trusted domain code that has already decided which events to record.
- The initial version is zero. On the first write, the primary key resolves concurrent attempts to create the stream. For subsequent commands, the database updates the version only if it still matches the expected value. The version update and the event batch share one transaction. On `Error::Conflict`, reload the state and reassess the command before retrying.
- `read::<Fato>(fluxo, cursor, limite)` returns events after the cursor. Start at zero and advance to the last version read. Ordering applies within a stream. The `recorded_ms` timestamp comes from the application clock and serves as metadata.
- `project` processes events after the checkpoint up to the version observed when the read began. Schedule this operation in your application or in a [Cron](cron.md) job. `query` reads only the materialized state. Compare the returned version with the write version to decide whether to wait for the projection to catch up.
- `rebuild` starts from the initial state and replaces the previous read model only after it finishes. A gap in the sequence or a projection error leaves the previous model intact. Concurrent projections check the checkpoint when saving. On `Error::ProjectionConflict`, retry synchronization from the new checkpoint.
- Version projection names, for example `resumo-v1`. To deploy an incompatible representation, rebuild `resumo-v2`, validate it, then switch queries to the new version. The event contract must still support decoding all historical events.

## Publish through the outbox

With the `cqrs` and `outbox` features, use `execute_with` or `append_with` to add a message to the [outbox](outbox.md) in the same commit. This snippet uses the inventory example's receipt command, which produces a single event. Construct `store` and `queue` with the same database, tenant, and schema.

```rust
use arara::{durable::Event, orm};

let fluxo = "produto-42";
let versao = 0;
let id = store.event_id(fluxo, versao + 1)?;
store.execute_with::<Estoque>(
    fluxo, versao, Comando::Receber(12),
    async |tx, fatos| {
        let mut evento = Event::typed(store.tenant(), "estoque", &fatos[0])
            .map_err(|_| orm::Error::Invalid("evento de estoque inválido"))?;
        evento.id = id;
        queue.enqueue(tx, &evento).await
    },
).await?;
```

If the outbox write fails, the command and its events roll back together. For batches, use one ID per version in order. Each ID derives from the tenant, stream name, and position. Keep broker destinations and prefixes separate for each application and environment. Use the [persistent event bus](durable.md) outside the transaction and deduplicate messages in the consumer.

## Limits and validation

- Tenant, stream, and projection names accept 1–128 ASCII characters drawn from letters, digits, `.`, `_`, and `-`. The API's tenant configuration has stricter rules.
- Each write and page accepts 1–128 events. A JSON record, including its `{"data":...}` envelope, can contain up to 4,000 bytes on Oracle or 65,536 bytes on PostgreSQL. The same limit applies to the materialized projection.
- Each stream has its own read model. Events across aggregates have no global ordering. Rehydrating an aggregate costs more as its event count grows. The store reads events in pages. Choose stream sizes and update intervals to suit the volume.
- The expected version protects against concurrent overwrites. If you lose the response after a commit, check the outcome before resubmitting the operation with a newer version.

The [tests](../tests/cqrs.rs) use disposable schemas. The PostgreSQL test requires permission to create schemas. The Oracle test requires a dedicated test schema, Oracle Client, and DDL privileges. It leaves the tables and records in place for inspection.

```sh
cargo test --locked -p arara --no-default-features --features cqrs --lib cqrs
cargo test --locked -p arara --all-features --test cqrs -- --ignored postgres --test-threads=1
ARARA_CQRS_ORACLE_TEST=1 cargo test --locked -p arara --no-default-features --features cqrs,oracle --test cqrs -- --ignored oracle
```
