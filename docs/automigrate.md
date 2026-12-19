# AutoMigrate

**English** · [Português (Brasil)](pt-BR/automigrate.md) · [All guides](README.md)

Call `plan_migration::<M>()` to compare a model with the database catalog and preview the SQL. The preview reads metadata only. Call `auto_migrate::<M>()` to recalculate the plan, apply the DDL, and verify the result. Both methods return `arara_orm::automigrate::Plan`, which provides the table name, the list of statements, and an `is_empty()` method.

## Example

This example assumes a `Database` connection configured for [PostgreSQL or Oracle](bancos.md). Apply schema changes during deployment with credentials that allow DDL. When using the ORM through Arara, import the types from `arara::orm` and include `crate_path = "arara::orm"` in the struct attribute.

```rust
use arara_orm::{Database, Model, NaiveDateTime, Result};

#[derive(Model)]
#[arara(table = "tarefas")]
struct Tarefa {
    #[arara(generated)]
    id: i64,
    descricao: String,
    prazo: Option<NaiveDateTime>,
    #[arara(soft_delete)]
    excluida_em: Option<NaiveDateTime>,
}

async fn preparar(db: &Database, aplicar: bool) -> Result<()> {
    let plano = db.plan_migration::<Tarefa>().await?;
    for comando in &plano.statements {
        println!("{comando}");
    }
    if aplicar && !plano.is_empty() {
        let resultado = db.auto_migrate::<Tarefa>().await?;
        println!("{} comando(s) aplicado(s)", resultado.statements.len());
    }
    Ok(())
}
```

If the table already has compatible `id` and `descricao` columns, the plan adds the two optional columns. Existing rows get NULL in both and remain visible. After applying the plan, another call with the same model returns an empty list.

```sql
-- PostgreSQL
ALTER TABLE tarefas ADD COLUMN prazo TIMESTAMP(6), ADD COLUMN excluida_em TIMESTAMP(6)
```

```sql
-- Oracle
ALTER TABLE tarefas ADD (prazo TIMESTAMP(6), excluida_em TIMESTAMP(6))
```

## How AutoMigrate decides what to change

| Condition | Action |
| --- | --- |
| Missing table | Create the table with a single-column primary key. The `generated` attribute creates an IDENTITY column |
| New `Option<T>` column | Add all new optional columns in a single ALTER TABLE statement |
| Existing column outside the model or a field marked `skip` | Preserve the existing column and ignore the in-memory field |
| New required column, even on an empty table | Stop before running DDL. Plan an initial value and a data migration |
| Type, nullability, primary key, or identity mismatch, or a computed column mapped for writes | Stop with `Error::Migration` |
| Secondary indexes, uniqueness constraints, relationships, renames, or removals | Define these changes in [versioned migrations](migrations.md) |

AutoMigrate compares simple physical names, optionally qualified by schema. It may treat a renamed optional field as a new column. Use `#[arara(column = "nome_anterior")]` to retain the original column name. Extra required columns without defaults can prevent new INSERTs. Check for these cases when mapping legacy tables. Metadata checks do not validate stored values, defaults, business rules, or every table constraint.

## Generated column types

| Rust field | PostgreSQL | Oracle |
| --- | --- | --- |
| `i64` | BIGINT | NUMBER(19) |
| `i32` | INTEGER | NUMBER(10) |
| `bool` | BOOLEAN | NUMBER(1) with a CHECK constraint allowing 0 and 1 |
| `String` | TEXT | VARCHAR2(1000 CHAR) |
| `Vec<u8>` | BYTEA | RAW(2000) |
| `Decimal` | NUMERIC | NUMBER |
| `f64` | DOUBLE PRECISION | BINARY_DOUBLE |
| `NaiveDateTime` | TIMESTAMP(6) | TIMESTAMP(6) |
| [`Uuid`](tipos.md) | UUID | RAW(16) |
| [`Json`](tipos.md) | JSONB | VARCHAR2(4000 BYTE) with document validation |

The type checker accepts existing VARCHAR columns on PostgreSQL and recognizes VARCHAR2 and RAW columns of other sizes on Oracle. Existing length limits and decimal scales still apply. On Oracle, AutoMigrate interprets NUMBER with scale zero and precision 1, 10, or 19 as a Boolean or integer. Use reviewed scripts when you need per-column control over precision, scale, length, or defaults.

## Deployment and concurrency

- Each call handles one model on its own connection. A preview does not lock the schema. To run the exact SQL approved in review, save it as a versioned migration.
- On PostgreSQL, AutoMigrate uses the same transaction-level lock as the script migrator. The DDL and the verification that follows run in the same transaction. Use the default READ COMMITTED isolation level and a trusted `search_path`. AutoMigrate excludes temporary tables, tables involved in inheritance, and unqualified tables resolved in another schema.
- On Oracle, each call combines changes into a single DDL statement. An implicit commit can leave changes in place even if verification fails. Run one deployment process at a time. After a failure, inspect the catalog and preview the plan again before applying it.
- AutoMigrate inspects the current structure without maintaining a version history or rollback scripts. Avoid managing the same objects through both mechanisms at the same time.

## Verify against a disposable database

The [contract test](../crates/arara-orm/tests/automigrate.rs) creates a dedicated table named `aorm_auto3`, writes data, changes the schema, checks for incompatibilities, and drops the table at the end. Use a configured test schema where this table does not already exist.

```sh
cargo test --locked -p arara-orm --all-features --lib automigrate
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --features postgres --test automigrate -- --ignored postgres
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --test automigrate -- --ignored oracle
```

## Catalog references

- [PostgreSQL pg_attribute](https://www.postgresql.org/docs/17/catalog-pg-attribute.html) and [pg_constraint](https://www.postgresql.org/docs/17/catalog-pg-constraint.html).
- [Oracle 19c ALL_TAB_COLS](https://docs.oracle.com/en/database/oracle/oracle-database/19/refrn/ALL_TAB_COLS.html), [ALL_CONSTRAINTS](https://docs.oracle.com/en/database/oracle/oracle-database/19/refrn/ALL_CONSTRAINTS.html), and [ALTER TABLE](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/ALTER-TABLE.html).
