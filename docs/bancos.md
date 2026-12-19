# PostgreSQL and Oracle

**English** · [Português (Brasil)](pt-BR/bancos.md) · [All guides](README.md)

Both providers use parameterized SQL, independent connection pools and local transactions. Enable only the features you need. Create each pool at startup and share its handle with routes using `clone()`. Initialization checks the connection with `ping()`.

| Operation | PostgreSQL | Oracle |
|---|---|---|
| Initialize | `Postgres::from_env().await?` | `Oracle::from_env().await?` |
| Query | `db.query_one(sql, &[&id]).await?` | `db.read(move \|c\| c.query_one::<String>(sql, &[&id])).await?` |
| Bind values | `$1`, `$2` | `:1`, `:2` or names in `execute_named` |
| Transaction | Async closure | Synchronous closure in `spawn_blocking` |
| Diagnostics | SQLSTATE in `DbError::Postgres` | OCI and DPI codes in `DbError::Oracle` |

## First run

Use your environment's secret manager to inject variables into the process. The examples use fictitious names. Percent-encode reserved characters in the credentials in the PostgreSQL URL. Keep the URL, password and bound query values out of logs.

**PostgreSQL.** Set `ARARA_POSTGRES_URL` using the format `postgresql://usuario:senha@db.example:5432/app?sslmode=require`. On Linux, building with native TLS usually requires `libssl-dev` and `pkg-config`. If you use a private CA, set `ARARA_POSTGRES_CA` to the path of a PEM certificate.

```sh
cargo run --locked --features postgres --example postgres
# In another terminal
curl http://127.0.0.1:3101/dobro/21
```

The provider upgrades `sslmode=prefer` to `require` and uses native TLS to validate the certificate chain and hostname. Explicit `sslmode=disable` is accepted only for a loopback IP or Unix socket with no additional CA. For a local development database, you can use `postgresql://usuario:senha@127.0.0.1:5432/app?sslmode=disable`. The configuration rejects `hostaddr` to prevent overriding the validated address. The pool runs Deadpool's session cleanup when reusing a connection.

**Oracle.** Install Oracle Client or Instant Client Basic 19c or later, matching the architecture of the executable. Set the native library search path before starting the process. Error `DPI-1047` means the client failed to load. Set `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD` and `ARARA_ORACLE_DSN`. Use a service name, as in `tcps://oracle.example:2484/APP_PDB`. Configure certificate trust and any wallet your installation requires in Oracle Net. Point `TNS_ADMIN` to the configuration directory.

```sh
cargo run --locked --features oracle --example oracle
# In another terminal
curl http://127.0.0.1:3102/dobro/21
```

The DSN accepts a DNS hostname or IPv4 address, an explicit port and a service name. The provider adds timeout parameters and, for TCPS, certificate name verification. The only plain TCP exception is `tcp://127.0.0.1:1521/FREEPDB1`. Adjust the port and service for your local environment. This version does not parse TNS aliases, host lists, full connect descriptors or additional DSN parameters. When reusing sessions, avoid carrying state across requests through `ALTER SESSION`, stateful packages or persistent security contexts.

Each example returns `{"resultado":42}` for the request shown and requires no existing tables. To check the HTTP layer with both database drivers, run `cargo check --locked --no-default-features --features postgres,oracle`.

## Limits

Combine the `ARARA_POSTGRES_` or `ARARA_ORACLE_` prefix with the suffixes below. You can also pass `PoolOptions` directly to `connect`. Five replicas with one eight-connection pool each can use up to 40 connections.

| Suffix | Default | Applies to |
|---|---:|---|
| `MAX_CONNECTIONS` | 8 | Maximum connections per pool. On Oracle, this also caps the number of concurrent blocking jobs. |
| `WAIT_MS` | 5000 | Pool acquisition in PostgreSQL and the semaphore queue in Oracle. Oracle also uses this value for the connection timeout, rounded to seconds. |
| `QUERY_MS` | 15000 | Statement execution and idle time within a transaction in PostgreSQL. Each network round trip in Oracle. |

All limits must be positive. A single Oracle query can require multiple network calls. Individual limits do not cap total request time. HTTP cancellation can coincide with a commit already in progress. After a communication failure, check the outcome before retrying a write or use an idempotency key.

## Transactional writes

These examples assume a `produtos` table with integer columns `id` and `estoque`. The stock decrement uses an atomic condition to prevent negative inventory. The closure returns `Err` if it cannot complete the operation. The provider rolls back on error and commits on success.

```rust
use arara::db::{DbError, DbResult, Postgres};

async fn baixar_pg(db: &Postgres, id: i32) -> DbResult<()> {
    db.transaction(async move |tx| {
        let sql = "UPDATE produtos SET estoque = estoque - 1 WHERE id = $1 AND estoque > 0";
        if tx.execute(sql, &[&id]).await? != 1 {
            return Err(DbError::Aborted);
        }
        Ok(())
    }).await
}
```

```rust
use arara::db::{DbError, DbResult, Oracle};

async fn baixar_ora(db: &Oracle, id: i32) -> DbResult<()> {
    db.transaction(move |tx| {
        let sql = "UPDATE produtos SET estoque = estoque - 1 WHERE id = :id AND estoque > 0";
        if tx.execute_named(sql, &[("id", &id)])? != 1 {
            return Err(DbError::Aborted);
        }
        Ok(())
    }).await
}
```

Use the connection supplied to the closure for every statement in the same transaction. Propagate errors with `?`. PostgreSQL also offers `db.execute` for a single statement. On Oracle, run DDL and any PL/SQL that commits separately from DML you may need to roll back. The `read` method opens a read-only Oracle transaction and ends it with a rollback.

Use `query_opt` for zero or one row, `query_one` for exactly one row and `query` for multiple rows. Since `query` loads the entire result set, apply filters and pagination in the database. Prefer `row.try_get(...)?` in PostgreSQL. On Oracle, request a type or tuple, such as `c.query::<(i32, String)>(sql, &[&id])`. Bound parameters represent values. Select SQL identifiers and sort order from a fixed list maintained by the application.

## Verification

```sh
cargo test --locked -p arara-db --all-features --lib
cargo test --locked --no-default-features --features postgres --test databases -- --ignored postgres_live
cargo test --locked --no-default-features --features oracle --test databases -- --ignored oracle_live
```

The first command runs without a server. The others use the connection variables described above. Run them only against disposable test databases with permission to create and drop tables and, on Oracle, a tablespace quota. Each write test creates a randomly named table and drops it on completion. An interrupted test may leave an `arara_t_*` table behind. The PostgreSQL timeout check calls `pg_sleep` and expects the server to cancel the query.

## References

- [tokio-postgres configuration](https://docs.rs/tokio-postgres/latest/tokio_postgres/config/struct.Config.html) and [native TLS](https://docs.rs/postgres-native-tls/latest/postgres_native_tls/).
- [Connection recycling in Deadpool](https://docs.rs/deadpool-postgres/0.14.2/deadpool_postgres/enum.RecyclingMethod.html) and [PostgreSQL session limits](https://www.postgresql.org/docs/current/runtime-config-client.html).
- [Oracle Client and ODPI-C](https://oracle.github.io/odpi/doc/installation.html), [Easy Connect Plus](https://docs.oracle.com/en/database/oracle/oracle-database/19/admqs/configuring-the-network-environment.html) and [TLS on Oracle 19c](https://docs.oracle.com/en/database/oracle/oracle-database/19/dbseg/about-configuring-tls-oracle-database.html).
- [Sessions and calls in the Rust driver for Oracle](https://docs.rs/oracle/0.6.3/oracle/struct.Connection.html).
