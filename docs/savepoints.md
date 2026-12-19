# Nested transactions with savepoints

**English** · [Português (Brasil)](pt-BR/savepoints.md) · [All guides](README.md)

Use `tx.savepoint(async |sp| { ... })` when part of an operation may fail and the remaining work is still useful. The block shares the connection and transaction of `tx`. Calling `tx.transaction(...)` has the same effect. Changes become permanent only when the outer transaction commits.

## Import example

The function below creates one row for each positive code. If it detects an invalid code after starting a group, it rolls back the whole group and continues with the next one. Unexpected errors, such as a lost connection or a foreign key violation, stop the import. In a development schema, create the table with `db.auto_migrate::<Registro>().await?` before calling the function. Use an empty table and distinct keys for this example.

```rust
use arara_orm::{Database, Error, Model, Result};

#[derive(Model)]
#[arara(table = "importacao")]
pub struct Registro {
    id: i64,
}

pub async fn importar(db: &Database) -> Result<Vec<usize>> {
    let grupos = [[1, 2], [3, -4], [5, 6]];
    db.transaction(async |tx| {
        let mut rejeitados = Vec::new();
        for (indice, ids) in grupos.iter().enumerate() {
            let resultado = tx.savepoint(async |sp| {
                for &id in ids {
                    if id <= 0 {
                        return Err(Error::Invalid("código inválido"));
                    }
                    sp.model::<Registro>().create(&Registro { id }).await?;
                }
                Ok(())
            }).await;
            match resultado {
                Ok(()) => {}
                Err(Error::Invalid("código inválido")) => rejeitados.push(indice),
                Err(erro) => return Err(erro),
            }
        }
        Ok(rejeitados)
    }).await
}
```

The function returns `[1]`, the index of the second group. The table contains records 1, 2, 5, and 6. The function inserted code 3 before rejecting -4, so it rolled back that insert. In a real import, validate as much data as possible before opening the transaction to keep lock times short.

## Behavior

| Event | Result |
| --- | --- |
| The inner function returns `Ok(valor)` | The parent receives the value and can commit or roll back all the work |
| The inner function returns `Err(erro)` | The ORM rolls back to the savepoint. The parent receives the error and can decide whether to continue |
| The inner function catches a SQL, [hook](ciclo.md), or [batch](lotes.md) error and returns `Ok` | The inner level is invalid. The ORM rolls it back and returns `Error::RollbackOnly` |
| Both the operation and the partial rollback fail | `Error::Rollback` preserves both errors and prevents a commit |
| The task cancels a savepoint after it starts | The transaction that opened the savepoint is marked for rollback. The application must abandon that level |
| Code uses the parent handle while a savepoint is active | The executor rejects the command to keep it separate from the child's changes |

Use `sp.model` for all queries inside the inner function. A call to `db.model` takes another connection from the pool. To create another level, call `sp.savepoint`. Propagate inner failures with `?` and handle only expected errors at the next level up. To abort the entire operation, propagate the error back to the function passed to `db.transaction`.

The names `arara_sp_1`, `arara_sp_2`, and so on are internal. On PostgreSQL, the ORM issues `RELEASE SAVEPOINT` both on success and after `ROLLBACK TO SAVEPOINT`. On Oracle, the ORM reuses the name assigned to the current nesting depth, and the savepoint expires at the end of the transaction. Limit these blocks to queries and reversible DML. Avoid DDL, manual transaction control, and procedures that commit. Use [migrations](migrations.md) for structural changes.

## Integration test

The [test for both drivers](../crates/arara-orm/tests/savepoints.rs) uses the `aorm_sp4` table. It requires a disposable database where the table does not yet exist and the [connection variables](bancos.md) are configured. It covers a uniqueness violation, a hook failure, nesting, misuse of the outer handle, and cancellation after a write.

```sh
cargo test --locked -p arara-orm --lib savepoint_tests
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --features postgres --test savepoints -- --ignored postgres
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --test savepoints -- --ignored oracle
```

See the PostgreSQL documentation for [ROLLBACK TO](https://www.postgresql.org/docs/current/sql-rollback-to.html) and [RELEASE](https://www.postgresql.org/docs/current/sql-release-savepoint.html), and the Oracle 19c documentation for [SAVEPOINT](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/SAVEPOINT.html) and [ROLLBACK](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/ROLLBACK.html).
