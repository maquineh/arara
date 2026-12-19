# Batch writes

**English** · [Português (Brasil)](pt-BR/lotes.md) · [All guides](README.md)

All four methods accept an input slice and a maximum batch size greater than zero. Each nonempty call runs in **one transaction**, even when it issues multiple SQL statements. When you use `tx.model`, the call joins the current transaction. A processing failure rolls back the operation or marks the outer transaction for rollback. Propagate errors with `?`.

| Method | Behavior | Return value |
| --- | --- | --- |
| `create_in_batches(&itens, tamanho)` | Inserts in input order and keeps each item paired with its key | `Vec<M>` with the supplied values and assigned keys |
| `save_in_batches(&itens, tamanho)` | Calls `save` for each record in input order. A missing key affects zero rows | Total affected rows |
| `update_in_batches(&ids, &alteracoes, tamanho)` | Applies the same changes to each group of primary keys | Total affected rows |
| `delete_in_batches(&ids, tamanho)` | Soft-deletes rows when the model declares `#[arara(soft_delete)]`. Otherwise, removes rows physically | Total affected rows |

## Import and correct a catalog

The example assumes a fresh `aorm_catalogo` table. To try it in a disposable schema, prepare the table with `db.auto_migrate::<Produto>().await?` before calling `importar`. The code uses explicit keys to combine multiple rows in one INSERT.

```rust
use arara_orm::{Database, Model, NaiveDateTime, Result, Value};

#[derive(Model)]
#[arara(table = "aorm_catalogo")]
struct Produto {
    id: i64,
    nome: String,
    ativo: bool,
    #[arara(soft_delete)]
    excluido_em: Option<NaiveDateTime>,
}

async fn importar(db: &Database) -> Result<()> {
    let produtos = ["Caderno", "Caneta", "Lápis"].into_iter()
        .enumerate()
        .map(|(i, nome)| Produto {
            id: i as i64 + 1,
            nome: nome.to_owned(),
            ativo: true,
            excluido_em: None,
        })
        .collect::<Vec<_>>();

    db.transaction(async |tx| {
        let mut novos = tx.model::<Produto>()
            .create_in_batches(&produtos, 100).await?;
        novos[0].nome = "Caderno A5".into();
        tx.model::<Produto>().save_in_batches(&novos[..1], 100).await?;

        let alteracoes = [("ativo", Value::from(false))];
        tx.model::<Produto>()
            .update_in_batches(&[2, 3], &alteracoes, 100).await?;
        tx.model::<Produto>().delete_in_batches(&[3], 100).await?;
        Ok(())
    }).await
}
```

When the transaction completes, product 1 has the corrected name and product 2 is inactive. Product 3 remains in the table with a deletion timestamp, hidden from ordinary queries. If any step fails, all four operations roll back.

## Choose a batch size

- **Explicit keys without hooks.** PostgreSQL uses `INSERT ... VALUES (...), (...)`. Oracle uses `INSERT ALL ... SELECT 1 FROM DUAL` against a local table. The ORM reduces the batch size if a multirow INSERT would exceed 60,000 parameters on PostgreSQL or 900 on Oracle. A single-item batch uses a regular INSERT.
- **Database-generated keys or active hooks.** The ORM calls `create` for each item to preserve callback order and the ID returned by the database. Read the rows again to see any columns changed by triggers.
- **Identical changes for multiple IDs.** Prefer `update_in_batches`. Both this method and `delete_in_batches` deduplicate IDs after validating and converting the key type. Each batch holds up to 1,000 IDs and runs the operation's hooks once per SQL statement. Use `save_in_batches` for different values per item. It runs the `save` hooks for each item. Repeating an ID in `save_in_batches` results in successive writes.
- **Memory and transaction duration.** Batch size controls how the ORM groups statements. The original slice, distinct IDs, and result vector can still require memory proportional to the input. For very large imports, split the data into smaller calls if your business rules allow partial commits.

Start directly with `db.model::<M>()` or `tx.model::<M>()`. The methods reject filters, additional scopes, `allow_all`, pagination, locking, ordering, and preloading. Empty input with a valid batch size returns zero or an empty vector without sending SQL. IDs must be unique within the application context. If a write also requires a tenant filter, run queries with both criteria inside a transaction.

## Tests

The [batch contract test](../crates/arara-orm/tests/batch.rs) checks how the ORM groups records, binds parameters, and recovers from failures. The first command runs without a server. Choose one of the next two commands according to your [database settings](bancos.md). Use a dedicated, disposable test schema because the suite creates and drops tables.

```sh
cargo test --locked -p arara-orm --all-features --test batch
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --features postgres --test batch -- --ignored postgres_batch
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --test batch -- --ignored oracle_batch
```

See the [Oracle 19c restrictions on multitable inserts](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/INSERT.html) and [PostgreSQL parameter limits](https://www.postgresql.org/docs/current/limits.html).
