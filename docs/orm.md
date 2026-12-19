# Arara ORM 0.4.x

**English** · [Português (Brasil)](pt-BR/orm.md) · [All guides](README.md)

Arara ORM is an asynchronous Rust library with a chainable API inspired by GORM. Each model is a Rust struct. The query builder validates column names and generates parameterized SQL for PostgreSQL or Oracle. Create a connection pool at startup and give each task a clone of `Database`.

Arara 1.0 bundles ORM 0.4.1. The standalone 0.4.0 archive used in the path example below has the same directory layout. With a local framework checkout named `arara`, use `../arara/crates/arara-orm` from a sibling project.

## Queries, relationships, and existing databases

The 0.4 guides cover [joins and subqueries](joins.md), [pagination and per-tenant schemas](schema.md), [savepoints](savepoints.md), [cascading writes](cascata.md), [UUID and JSON](tipos.md), [telemetry](telemetria.md), and [generating a model from a table](gerador.md).

## Adopting the ORM

The [runnable catalog example](catalogo.md) shows five features working together. You can adopt each one independently in existing models.

1. Test the new binary against your current schema. The `Model` macro follows the v0.2 conventions. If you implement `Model` manually, `SOFT_DELETE` and `HOOKS` both default to `None`.
2. Before creating tables or adding optional fields, review the SQL with [`plan_migration`](automigrate.md). If you use versioned migrations, record the change in a new migration and leave previous versions intact. If you call `auto_migrate` directly, run it in a separate deployment step.
3. To enable [soft deletes and hooks](ciclo.md), add `#[arara(soft_delete)]` to the field and `#[arara(table = "itens", hooks)]` to the model as needed. Older readers ignore the deletion timestamp. Update reports and handwritten SQL before enabling soft deletes.
4. Start [batch writes](lotes.md) with a fresh, unfiltered query. For [nested relationships](preload.md), combine `Preload::new()` with methods ending in `_with`. The v0.2 shortcuts are still available.

## Using the ORM without an HTTP server

The standalone distribution contains three crates. Keep their directories side by side when copying the project. The ORM depends on `arara-db` and `arara-orm-derive`. You can use it in command-line tools, Tokio workers, and other frameworks.

| Crate | Purpose |
| --- | --- |
| `arara-db` | Connection pools, TLS, parameters, low-level transactions, and connection limits |
| `arara-orm-derive` | Compile-time macro for mapping models and validating column names |
| `arara-orm` | Queries, transactions, relationships, migrations, and the `arara-migrate` and `arara-model` binaries |

If your Rust project sits next to the standalone distribution, add the following dependencies. Adjust the path if you extracted the distribution elsewhere. For Oracle, replace `postgres` with `oracle`. You can also enable both drivers in a single binary.

```toml
[dependencies]
arara-orm = { path = "../arara-orm-v0.4.0/crates/arara-orm", default-features = false, features = ["postgres"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

## First run with PostgreSQL

Use a disposable development schema. Set `ARARA_POSTGRES_URL` and, if you use a private certificate authority, `ARARA_POSTGRES_CA`. See the [connection guide](bancos.md). Run these commands from the root of either distribution.

```sh
cargo run --locked -p arara-orm --bin arara-migrate -- postgres ./migrations status
cargo run --locked -p arara-orm --bin arara-migrate -- postgres ./migrations up
cargo run --locked -p arara-orm --example livros -- postgres
```

The first command lists pending versions. The second creates the `livros` table and its author index. The third inserts a book, reads it under a lock, updates the year, checks the result, deletes the row, and rolls back the demo transaction. The migration leaves the table and index in place. The ID sequence can advance even when the transaction rolls back.

## First run with Oracle

Configure Oracle Client and set `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD`, and `ARARA_ORACLE_DSN`. Run the [DUAL read test](oracle-orm.md) before applying migrations. The example uses identity columns, pagination, and column types designed for Oracle 19c. Validation against a live Oracle server is still pending.

```sh
cargo run --locked -p arara-orm --no-default-features --features oracle --bin arara-migrate -- oracle ./migrations status
cargo run --locked -p arara-orm --no-default-features --features oracle --bin arara-migrate -- oracle ./migrations up
cargo run --locked -p arara-orm --no-default-features --features oracle --example livros -- oracle
```

## Defining a model, reading, and writing

```rust
use arara_orm::{Database, Error, Model, Op, Result, db::Postgres};

#[derive(Model, Clone, Debug)]
#[arara(table = "livros")]
struct Livro {
    #[arara(generated)]
    id: i64,
    titulo: String,
    autor: String,
    ano: i32,
}

#[tokio::main]
async fn main() -> Result<()> {
    let db = Database::from_postgres(Postgres::from_env().await?);
    let inserido = db.model::<Livro>().create(&Livro {
        id: 0,
        titulo: "Ventos do Amazonas".into(),
        autor: "Autora de exemplo".into(),
        ano: 2025,
    }).await?;

    let livros = db.model::<Livro>()
        .filter(Livro::COL_AUTOR, "Autora de exemplo")
        .filter_op(Livro::COL_ANO, Op::Ge, 2020)
        .order_desc(Livro::COL_ANO)
        .limit(10)
        .find().await?;
    println!("{} livros na página", livros.len());

    db.transaction(async |tx| {
        let mut livro = tx.model::<Livro>().for_update().get(inserido.id)
            .await?.ok_or(Error::NotFound)?;
        livro.ano = 2026;
        tx.model::<Livro>().save(&livro).await?;
        Ok(())
    }).await?;

    db.model::<Livro>().filter("id", inserido.id).delete().await?;
    Ok(())
}
```

For Oracle, use `Database::from_oracle(arara_orm::db::Oracle::from_env().await?)`. The rest of the example stays the same. When using the ORM through the framework, import from `arara::orm` and use `#[arara(table = "livros", crate_path = "arara::orm")]`.

### Model conventions

- Declare the table explicitly with `#[arara(table = "schema.tabela")]` or supply just the table name. The macro accepts non-generic structs with named fields and a single primary key.
- The default primary key is the Rust field `id`. Use `#[arara(primary_key)]` to select another field. Keys cannot be `Option` values. For a database-generated identity, mark an `i64` field with `#[arara(generated)]`. The INSERT ignores the supplied key value and returns the ID in the same statement.
- Use `#[arara(column = "nome_sql")]` to map a field to a different column name. The `COL_NOME_DO_CAMPO` constants hold physical column names. The ORM skips fields marked `#[arara(skip)]` on writes and initializes them with `Default` on reads. Use this attribute for relationship fields.
- Use simple, unquoted SQL identifiers of up to 63 bytes per segment. Avoid reserved words and names that require quoting to preserve case. Check for shorter limits on older databases.

| Rust | PostgreSQL | Oracle |
| --- | --- | --- |
| `i32` or `i64` | INTEGER or BIGINT | NUMBER(10) or NUMBER(19) within the Rust type's range |
| `String` | TEXT or VARCHAR | VARCHAR2 |
| `bool` | BOOLEAN | NUMBER(1) with 0 or 1 |
| `arara_orm::Decimal` | NUMERIC(p,s) | NUMBER(p,s) |
| `arara_orm::NaiveDateTime` | TIMESTAMP(6) | TIMESTAMP(6) |
| `f64` | DOUBLE PRECISION | BINARY_DOUBLE |
| `Vec<u8>` | BYTEA | RAW |
| `Uuid` | UUID | RAW(16) |
| `Json` | JSONB | VARCHAR2(4000 BYTE) with a CHECK constraint |
| `Option<T>` | Nullable column | Nullable column |

Use `Decimal` for amounts that require exact precision. Choose a precision and scale that fit your data and validate rounding in your business logic. Timestamps have no time zone and support up to six fractional digits for seconds. The Oracle driver rejects empty text and binary values to prevent silent conversion to NULL.

### Queries and safeguards

| Method | Behavior |
| --- | --- |
| `create(&item)` | Inserts a row and returns the supplied model with its generated key. Read the row again to see changes made by triggers or other defaults |
| `get(id)`, `first()` | Both return `Option<M>`. The first method looks up a primary key and the second limits the query to one row |
| `find()`, `count()` | Returns matching models or counts all matching rows before pagination |
| `filter`, `filter_op`, `filter_in` | Combines comparisons with AND. Operators include Eq, Ne, Gt, Ge, Lt, Le, and Like |
| `order_by`, `order_desc`, `limit`, `offset` | Provides stable pagination with the primary key as a tiebreaker |
| `project(&["id","titulo"])`, `pluck::<String>("autor")` | Selects columns in the requested order or returns a list of typed values |
| `save(&item)` | Updates editable columns and preserves the key and deletion marker. Returns zero if the row is missing. Never inserts a row implicitly |
| `update("ano", 2026)`, `updates(&[("ano", 2026.into())])` | Updates only the specified columns |
| `delete()` | Soft-deletes rows on models with `soft_delete` and physically deletes rows on other models |
| `select_sql()`, `insert_sql`, `update_sql`, `delete_sql()` | Returns SQL and bind parameters for inspection without running the statement |

`update`, `updates`, `delete`, `restore`, and `force_delete` reject unfiltered queries with `Error::MissingFilter`. To change all rows, call `allow_all()` explicitly. The builder rejects UPDATE and DELETE queries with pagination, ordering, or locking. An empty IN list produces a predicate that is always false. Each IN list accepts up to 1,000 values. To match NULL in an optional column, use `filter("nota", None::<String>)`. Filters use database types and check the range of integer conversions.

The model mapping supplies SQL identifiers. The builder binds values separately, including pagination parameters. For custom SQL, pass expected result types in column order to `Executor::run(Statement::new(sql, params, columns))`. Leave `columns` empty for a write that returns no rows. Review raw SQL yourself. Never concatenate user input into a statement.

### Transactions

`db.transaction(async |tx| { ... })` commits on `Ok` and requests a rollback on `Err`. For manual control, use `db.begin().await?`, `tx.commit().await?`, and `tx.rollback().await?`. Commands on `tx` run serially on the same connection. Use `tx.model` inside the transaction. A query through `db.model` still uses the pool and runs outside the transaction.

An executor failure ends the transaction and prevents a later commit. Propagate local validation errors with `?` as well. Dropping the handle without requesting a commit signals an asynchronous rollback. Call rollback explicitly if you need to wait for completion. A connection failure during commit can leave the outcome unknown. Use a unique reference when retrying an operation.

Use `tx.model::<Livro>().for_update().get(id)` to lock a row before changing it. On Oracle, avoid combining that lock with pagination or `first()`. Keep DDL separate from transactional DML. Oracle migrations record interrupted runs for reconciliation. Use [savepoints](savepoints.md) for nested transactions on the same connection. The ORM does not support distributed transactions.

## Further reading

- [Migration CLI, API, and failure recovery](migrations.md)
- [Relationships, preloading, and join tables](relacionamentos.md)
- [Runnable integration contract for both databases](../crates/arara-orm/tests/contract.rs)
- [Oracle DDL documentation](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/COMMIT.html) and [pagination](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/SELECT.html)
- [PostgreSQL RETURNING](https://www.postgresql.org/docs/current/dml-returning.html)
- [GORM transaction reference](https://gorm.io/docs/transactions.html)
