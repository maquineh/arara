# Arara ORM migrations

**English** · [Português (Brasil)](pt-BR/migrations.md) · [All guides](README.md)

The migrator runs explicit versions in ascending order by positive integer. Each version has a name, statements to apply it (`up`), and statements to roll it back (`down`). The program selects the SQL for the database dialect. The migrator does not infer statements from Rust model changes.

To synchronize optional fields or create tables from Rust models, see [AutoMigrate](automigrate.md). The CLI works with versioned scripts and checksums in the migration history. AutoMigrate compares models with the current database catalog.

## Run the standalone CLI

The `arara-orm` package includes the `arara-migrate` binary. You can use it without starting the web server. Set the [connection variables](bancos.md) for a migration account and run the commands from the project root. Use a disposable database for this example, which creates the `livros` table and the `ix_livros_autor` index.

```sh
cargo run --locked -p arara-orm --bin arara-migrate -- postgres ./migrations status
cargo run --locked -p arara-orm --bin arara-migrate -- postgres ./migrations up
cargo run --locked -p arara-orm --bin arara-migrate -- postgres ./migrations status
```

After both versions are applied, the following command removes just the index. A second rollback would drop the table and its data. Check the current state before rolling back.

```sh
cargo run --locked -p arara-orm --bin arara-migrate -- postgres ./migrations down 1
```

To use Oracle, install Oracle Client, configure the service, and enable the corresponding feature. The status command may create the history table on its first run.

```sh
cargo run --locked -p arara-orm --no-default-features --features oracle --bin arara-migrate -- oracle ./migrations status
cargo run --locked -p arara-orm --no-default-features --features oracle --bin arara-migrate -- oracle ./migrations up
```

To build one binary for both drivers, run `cargo build --locked -p arara-orm --all-features --release --bin arara-migrate`. See `arara-migrate --help` for options. The `down` command requires an explicit step count. Set `ARARA_MIGRATIONS_TABLE` to customize the history table name. Invalid invocations and database failures return a nonzero exit code. The `status` command prints a table showing the version, state, name, and checksum even when an operation requires reconciliation.

### Organize migration scripts

Pass the parent directory of the dialect directories to the CLI. It appends `postgres` or `oracle` according to the selected option. The project includes these files.

| Relative path | Purpose |
| --- | --- |
| `migrations/postgres/001_livros/up/001.sql` | Creates the PostgreSQL table with an identity key |
| `migrations/oracle/001_livros/up/001.sql` | Creates the Oracle table with an identity key |
| `migrations/postgres/002_indice_autor/up/001.sql` | Creates the author index |
| `migrations/postgres/002_indice_autor/down/001.sql` | Drops the index during rollback |

Each version directory follows the `NNN_nome` pattern. Names can contain ASCII letters, digits, underscores, and hyphens. Each version must contain exactly two nonempty subdirectories, `up` and `down`. Each file holds one UTF-8 statement. Name files `001.sql`, `002.sql`, and so on. The loader rejects extra entries, duplicate versions, symbolic links within the plan, and inconsistent numbering. Use positive numbers of at least three digits with the same width throughout each directory. Version numbers may have gaps.

Files run in **ascending order** in both directions. If one version creates two tables and one depends on the other, the first `down` file must drop the dependent table. During rollback, the migrator reverses the order of versions while preserving file order within each directory. Use the same trusted directory and line endings for every installation in an environment.

## Define and apply migrations with the Rust API

This example uses the `arara-orm` package directly. If your application imports the integrated module, replace `arara_orm` with `arara::orm`.

```rust
use arara_orm::{
    Database, Dialect, Executor, Result,
    migration::{Migration, Migrator, State},
};

pub async fn instalar(db: &Database) -> Result<Vec<i64>> {
    let criar: &[&str] = match db.dialect() {
        Dialect::Postgres => &[
            "CREATE TABLE produtos (id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, nome VARCHAR(120) NOT NULL)",
        ],
        Dialect::Oracle => &[
            "CREATE TABLE produtos (id NUMBER(19) GENERATED ALWAYS AS IDENTITY PRIMARY KEY, nome VARCHAR2(120 CHAR) NOT NULL)",
        ],
    };
    let plano = [
        Migration::new(10, "produtos", criar, &["DROP TABLE produtos"]),
        Migration::new(
            20, "indice_nome",
            &["CREATE INDEX ix_produto_nome ON produtos (nome)"],
            &["DROP INDEX ix_produto_nome"],
        ),
    ];
    let m = Migrator::new(&plano)?.with_history("loja_migrations")?;
    for v in m.status(db).await? {
        if v.state == State::Pending {
            println!("Pendente {} {}", v.version, v.name);
        }
    }
    m.up(db).await
}
```

- `status(db)` creates the history table if necessary and verifies the plan. It requires a connection with migration privileges and leaves application tables untouched.
- `up(db)` applies all pending versions in order and returns the version numbers it ran. Calling it again without changes returns an empty list.
- `down(db, 1)` removes only the index in this example. With both versions applied, `down(db, 2)` removes the index and then drops the table **and its data**. A step count of zero or a count greater than the number of installed versions returns an error before any scripts run.

The default history table is `arara_schema_migrations`. Use the optional `with_history` method to separate migration plans for different applications in the same schema. Choose a simple SQL name of up to 30 bytes that begins with an ASCII letter and contains only ASCII letters, digits, and underscores. Use the same name every time you run the plan.

Each entry in `up` or `down` represents **one complete statement**. You can load a statement at compile time with `include_str!("001_create.sql")`. The executor preserves semicolons inside strings and blocks. Omit the SQL*Plus terminator for plain Oracle SQL. For PL/SQL, supply the entire block ending in `END;` and omit the line containing the slash.

Accept only trusted scripts reviewed by your team. Leave transaction control to the migrator. It performs a basic check for transaction commands at the beginning of the text without fully parsing the SQL. Use dedicated migration credentials during deployment, separate from application credentials, and select a controlled schema. Review your backup and the potential impact on data before running `down`.

## Drift detection and concurrency

The history records the version, name, SHA-256 checksum, phase, and last modification time. The checksum covers the version, name, order, and exact contents of statements in both directions, including line endings. Standardize SQL files on UTF-8 with LF line endings. Applied history must match a prefix of the plan, with no retroactive changes, unknown versions, or skipped entries. To change an installed version, add a new one. Rolling back a version removes its row from the active history. Keep deployment records separately if you need a historical audit trail.

**PostgreSQL** uses a fixed-key transaction-level advisory lock to serialize Arara migrators in the same database, including initial creation of the history table. The entire batch for one call runs in a single transaction. A failure rolls back transactional statements and history updates. Use the default `READ COMMITTED` isolation level. Operations that must run outside a transaction, such as `CREATE INDEX CONCURRENTLY`, need a separate process.

**Oracle** DDL can commit changes implicitly. The migrator waits up to five seconds for a lock on the history table, verifies the plan, writes `dirty_up` or `dirty_down`, and commits that reservation before running the script. Another migration attempt during execution finds the reservation and fails. On completion, the migrator commits the `applied` state or removes the rolled-back row. Between versions, it checks the history again under lock. A failure can leave previous versions committed and one version partially applied. Schedule one deployment at a time.

| State | Meaning | Action |
| --- | --- | --- |
| `Pending` | Version has no history entry | Apply with `up` |
| `Applied` | Version installed and checksum verified | Keep it or roll back in reverse order |
| `DirtyUp` | Installation in progress or interrupted | Check the running process and schema |
| `DirtyDown` | Rollback in progress or interrupted | Check the running process and schema |

## Recover from an interrupted Oracle migration

1. Check whether another migration is still running. Start recovery only when all other migrators have stopped.
2. Review `status(db)`, the history, the deployment logs, and the actual state of the objects and data affected by each statement. Back up the history and the database before intervening.
3. Work with the database administrator to complete any missing statements or restore the previous state. A fully installed version should have phase `applied`. A fully rolled-back version should have no history entry. Correct only the reconciled version through a controlled, audited operation that checks the version, checksum, and original phase.
4. Verify the plan again and test the schema before resuming deployments. The library leaves stale reservations in place because elapsed time cannot tell you which statements committed.

## Tests

The integration commands use the [selected driver's variables](bancos.md), require DDL privileges, and create temporary test objects with unique names. Run them on a disposable database. An interruption can leave tables with the prefix `mig_h_` or `mig_t_`.

```sh
cargo test --locked -p arara-orm --bin arara-migrate
cargo test --locked -p arara-orm --lib migration::
cargo test --locked -p arara-orm --test migrations
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --features postgres --test migrations -- --ignored postgres_migrations
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --test migrations -- --ignored oracle_migrations
```

The tests cover installation, idempotency, detection of changes to `down`, rollback, reapplication, and an intentional DDL failure. The PostgreSQL test also runs two concurrent installations. The Oracle test checks that a reservation persists after an error and prevents further attempts.

## References

- [PostgreSQL advisory locks](https://www.postgresql.org/docs/current/explicit-locking.html#ADVISORY-LOCKS)
- [Oracle 19c COMMIT and DDL](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/COMMIT.html)
- [Oracle 19c LOCK TABLE](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/LOCK-TABLE.html)
