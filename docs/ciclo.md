# Soft deletes and hooks

**English** · [Português (Brasil)](pt-BR/ciclo.md) · [All guides](README.md)

Enable soft deletes per model by marking a single `Option<NaiveDateTime>` column with `#[arara(soft_delete)]`. The macro checks the type at compile time. The `hooks` struct attribute enables `Hooks` callbacks. You can use either feature independently.

## Complete example

The example creates an account, deletes it, queries it, and restores it in a single transaction. Prepare the table first with a versioned migration or, in a development schema, with `db.auto_migrate::<Conta>().await?`.

```rust
use arara_orm::{Database, Error, Hooks, Model, NaiveDateTime, Result};

#[derive(Model)]
#[arara(table = "contas", hooks)]
pub struct Conta {
    #[arara(generated)]
    id: i64,
    nome: String,
    #[arara(soft_delete)]
    removida_em: Option<NaiveDateTime>,
    #[arara(skip)]
    exibicao: String,
}

impl Hooks for Conta {
    fn before_save(&mut self) -> Result<()> {
        self.nome = self.nome.trim().to_owned();
        if self.nome.is_empty() {
            return Err(Error::Invalid("nome obrigatório"));
        }
        Ok(())
    }

    fn after_find(&mut self) -> Result<()> {
        self.exibicao = format!("{} · {}", self.id, self.nome);
        Ok(())
    }
}

pub async fn exemplo(db: &Database) -> Result<i64> {
    db.transaction(async |tx| {
        let conta = tx.model::<Conta>().create(&Conta {
            id: 0,
            nome: "   Ana ".into(),
            removida_em: None,
            exibicao: String::new(),
        }).await?;
        let id = conta.id;
        assert_eq!(conta.nome, "Ana");
        assert_eq!(tx.model::<Conta>().filter("id", id).delete().await?, 1);
        assert!(tx.model::<Conta>().get(id).await?.is_none());
        let removida = tx.model::<Conta>().only_deleted().get(id)
            .await?.ok_or(Error::NotFound)?;
        assert!(removida.removida_em.is_some());
        assert_eq!(tx.model::<Conta>().filter("id", id).restore().await?, 1);
        Ok(id)
    }).await
}
```

In the full framework, replace `arara_orm` with `arara::orm` and add `crate_path = "arara::orm"` to the struct attribute. In Arara Web, `App::new().orm(db)` provides the same `Database` through `Extension`.

## Visibility and writes

| Operation | Effect on a model with soft deletes |
| --- | --- |
| `find`, `first`, `get`, `count`, `project`, and `pluck` | Selects only rows without a deletion timestamp |
| `with_deleted()` | Includes both active and deleted rows in the current query |
| `only_deleted()` | Selects only rows with a deletion timestamp |
| `delete()` | Sets the UTC deletion timestamp only where it is NULL. Repeating the operation affects zero rows |
| `restore()` | Clears the timestamp on deleted rows that match the filters |
| `force_delete()` | Executes a physical DELETE within the current scope. To purge a previously deleted row, use `only_deleted().filter("id", id).force_delete()` |
| `update`, `updates`, and `save` | Respect the read scope. The default scope protects deleted rows |
| `delete_sql()`, `restore_sql()`, and `force_delete_sql()` | Show SQL and parameters without running callbacks |

On models without the attribute, `delete` still removes rows physically. Both `restore` and `only_deleted` require a deletion column. The ORM rejects `only_deleted().delete()`. Bulk changes still require an explicit filter or `allow_all()`, even with `only_deleted()`. The ORM rejects inserts marked as deleted and prevents direct changes to the marker through `update`. The `save` method ignores this column.

The database clock supplies the timestamp through [statement_timestamp and AT TIME ZONE on PostgreSQL](https://www.postgresql.org/docs/current/functions-datetime.html) or [SYS_EXTRACT_UTC on Oracle](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/SYS_EXTRACT_UTC.html). The database stores UTC as a TIMESTAMP without a time zone. Deleted rows still occupy unique keys and retain their references. If you need to reuse a business identifier, define the uniqueness rule in your schema. Soft deletes neither erase personal data nor trigger DELETE cascades.

The source scope does not change the scope of descendants in [preloads](preload.md). You can retrieve a deleted parent with `with_deleted`, but only active children and links remain visible. Restoring a parent leaves its deleted children unchanged.

## Hook order

All methods return `Result<()>` and default to empty implementations. Callbacks run synchronously and receive a model or information about the operation.

| Operation | Order |
| --- | --- |
| `create` | `before_save(&mut self)` → `before_create(&mut self)` → INSERT → `after_create(&self)` with the ID → `after_save(&self)` |
| `save` | `before_save(&mut self)` → `before_update(changes)` → UPDATE → `after_update(n)` → `after_save(&self)` if the row changed |
| `update` and `updates` | `before_update(changes)` → UPDATE → `after_update(n)` |
| `delete` and `force_delete` | `before_delete(permanent)` → SQL statement → `after_delete(permanent, n)` |
| `restore` | `before_restore()` → UPDATE → `after_restore(n)` |
| Model read | Decode → `after_find(&mut self)` → preload relationships |

`changes` has type `&[(&str, Value)]`, `n` is the number of affected rows as a `u64`, and `permanent` is a `bool` indicating physical deletion. Partial update and deletion callbacks are associated functions. They run once per statement, even when it affects zero rows, without loading each row from the database. To validate partial updates, implement `before_update` as well as `before_save`. Projections and handwritten SQL bypass hooks.

For `create` and `save`, the ORM works on a copy reconstructed from the persisted fields. Fields marked `skip` start with `Default` and the caller's original value remains unchanged. The `save` hook cannot redirect a write to a different key or change the deletion marker. Use `after_find` for display fields and preserve the keys that relationships use.

## Errors and transactions

A write with hooks starts its own transaction or joins the transaction associated with `tx.model`. Callbacks that follow the SQL statement still run **before commit**. A failure rolls back the write. In a caller-managed transaction, a failure marks the transaction for rollback and `commit()` returns `Error::RollbackOnly` even if the caller catches the callback error. Propagate errors with `?`. For [batch writes](lotes.md), this rule covers every group in the call.

Avoid network requests, email, and other external effects in callbacks. Rolling back the database cannot undo external effects. For asynchronous processing, write an event to a table in the same transaction and publish it after commit. See the [runnable contract test](../crates/arara-orm/tests/lifecycle.rs).
