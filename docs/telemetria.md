# SQL operation telemetry

**English** · [Português (Brasil)](pt-BR/telemetria.md) · [All guides](README.md)

Telemetry is optional. Enable `telemetry` in the standalone library or `orm-telemetry` in Arara Web, together with `postgres` or `oracle`. The ORM creates instruments on first use and reuses them. **Install the global meter provider before the first query**, including AutoMigrate. If you skip this step, `tracing` events remain available, but the instruments may stay bound to a provider that never exports metrics for the lifetime of the process.

## What the ORM measures

For each SQL statement it sends, the ORM executor records duration and updates either a row counter or a failure counter. A batch write with three statements produces three measurements. The duration covers the SQL call as observed by the client. The ORM does not time internal savepoint commands, transaction start and end, or application callbacks as separate steps.

| Instrument in the `arara-orm` scope | Type | Meaning |
| --- | --- | --- |
| `db.client.operation.duration` | Histogram in seconds | Duration of each operation. The histogram count includes successes and failures |
| `arara.orm.operation.errors` | Failure counter | Increments once for each failed statement or canceled wait |
| `arara.orm.operation.rows` | Row counter | Totals the rows returned by a query or affected by a write |

The `db.system.name` attribute is either `postgresql` or `oracle.db`. The `db.operation.name` attribute represents the first recognized keyword, such as `SELECT`, `INSERT`, or `UPDATE`. Unknown statements and statements starting with a comment get `OTHER`. Only failures include `error.type`. The ORM uses fixed error categories such as `pool_timeout`, `database`, and `decode`. The value `cancelled` means the future was dropped while waiting. It does not establish the state of the transaction on the server. A soft delete appears as `UPDATE`. A successful `SELECT COUNT(*)` returns one row regardless of the count it contains.

## Local setup

Enable the feature in the consuming application's Cargo.toml. Use the same OpenTelemetry API version series for the SDK and exporter. This development example exports metrics to the terminal and assumes you unpacked the packages alongside the application.

```toml
[dependencies]
arara-orm = { path = "../arara-orm-v0.4.0/crates/arara-orm", features = ["telemetry", "postgres"] }
opentelemetry = { version = "0.31", default-features = false, features = ["metrics"] }
opentelemetry_sdk = { version = "0.31", default-features = false, features = ["metrics"] }
opentelemetry-stdout = { version = "0.31", default-features = false, features = ["metrics"] }
tracing-subscriber = { version = "0.3", features = ["env-filter"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

The following example reads from PostgreSQL using the [database environment variables](bancos.md) and explicitly shuts down the provider to finish exporting. Run it in a fresh process. If you already have a logging subscriber, add the ORM filter to its configuration and keep the settings for other libraries.

```rust
use arara_orm::{Database, Executor, Kind, Statement, db::Postgres};
use opentelemetry_sdk::metrics::SdkMeterProvider;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter("off,arara_orm::sql=debug")
        .init();

    let provider = SdkMeterProvider::builder()
        .with_periodic_exporter(opentelemetry_stdout::MetricExporter::default())
        .build();
    opentelemetry::global::set_meter_provider(provider.clone());

    let db = Database::from_postgres(Postgres::from_env().await?);
    let stmt = Statement::new("SELECT 1::bigint".to_owned(), vec![], vec![Kind::I64]);
    let result = db.run(stmt).await;

    tokio::task::spawn_blocking(move || provider.shutdown()).await??;
    result?;
    Ok(())
}
```

For Oracle, disable the ORM's default features, set `features = ["telemetry", "oracle"]`, and switch the driver to `Database::from_oracle(arara_orm::db::Oracle::from_env().await?)`. An equivalent read query is `SELECT CAST(1 AS NUMBER(19)) FROM DUAL`. In production, configure an exporter compatible with your collector in the application process. The application configures the URL, authentication, SDK, and export policy. The ORM leaves those settings untouched.

## Logs and correlation

The `tracing` target is `arara_orm::sql`. The `db.client.operation` span inherits the current task's tracing context. Success events use DEBUG with `duration_ms`, `failed=false`, and `affected`. Failures use WARN with `failed=true` and `error.type`. To export spans to a collector, the application must install a compatible tracing layer. The meter provider operates independently.

The module records the statement category and omits raw SQL, parameters, table names, schemas, client identifiers, and error text. This applies to the ORM module. Applications and drivers maintain their own logs. Keep `Statement`, DSNs, and bound values out of shared logs. Avoid including user data in spans surrounding a query.

## Verification

Local tests use the OpenTelemetry instrument API with an in-memory collector and a test subscriber. Integration tests perform two reads, one inside a transaction and one outside it. They verify that each statement produces one event and that the event omits the test column name. Choose a configured development database.

```sh
cargo test --locked -p arara-orm --all-features --lib telemetry
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --all-features --lib -- --ignored postgres_telemetry
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --all-features --lib -- --ignored oracle_telemetry
```

See the [database metric conventions](https://opentelemetry.io/docs/specs/semconv/db/database-metrics/), [Rust provider builder](https://docs.rs/opentelemetry_sdk/0.31.0/opentelemetry_sdk/metrics/struct.MeterProviderBuilder.html), and [stdout exporter](https://docs.rs/opentelemetry-stdout/0.31.0/opentelemetry_stdout/struct.MetricExporter.html).
