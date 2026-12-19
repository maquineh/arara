# Generate a Rust model from an existing table

**English** · [Português (Brasil)](pt-BR/gerador.md) · [All guides](README.md)

The [arara-model binary](../crates/arara-orm/src/bin/arara-model.rs) reads catalog metadata and generates a Rust struct. It binds schema and table names as parameters. It does not read application rows or issue DDL.

Set the [driver environment variables](bancos.md) for an account that can read the target schema's metadata. The command writes Rust source to standard output and diagnostics to standard error. If a column fails validation, the command exits with an error before writing any part of the struct.

## PostgreSQL

Set `ARARA_POSTGRES_URL`. To use the `livros` table from the [sample migrations](migrations.md), run the following command from the workspace root.

```sh
cargo run --locked -p arara-orm --bin arara-model -- postgres public.livros --name Livro
```

If you installed the sample in `public`, you should see this model.

```rust
#[derive(Clone, arara_orm::Model)]
#[arara(table = "public.livros")]
pub struct Livro {
    #[arara(primary_key, generated)]
    pub id: i64,
    pub titulo: String,
    pub autor: String,
    pub ano: i32,
}
```

To use `arara::orm` in a web application, enable `orm` and the driver. The `--arara` option adjusts the `crate_path` attribute and type references. Save the output to a temporary directory so you can review it before adding it to your application.

```sh
dir=$(mktemp -d)
cargo run --locked -p arara-orm --bin arara-model -- postgres public.livros --name Livro --arara > "$dir/livro.rs" &&
  rustfmt --edition 2024 "$dir/livro.rs" &&
  cat "$dir/livro.rs"
```

## Oracle

Configure the [Oracle Client](oracle-orm.md), `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD` and `ARARA_ORACLE_DSN`. The first command uses the current schema. The second shows a hypothetical legacy table with three columns whose domains are known.

```sh
cargo run --locked -p arara-orm --no-default-features --features oracle --bin arara-model -- oracle livros --name Livro
cargo run --locked -p arara-orm --no-default-features --features oracle --bin arara-model -- oracle app.pessoas --name Pessoa --uuid referencia --bool ativo --json atributos
```

## Options and mapping rules

| Option | Behavior |
| --- | --- |
| `--name Livro` | Sets the PascalCase Rust name. By default, `pedido_item` becomes `PedidoItem`. Plurals are preserved |
| `--arara` | Uses the framework's re-export. The default is `arara_orm` |
| `--uuid referencia` | Maps `RAW(16)` to `Uuid` when the column stores 16-byte UUIDs |
| `--bool ativo` | Maps `NUMBER(1,0)` to `bool` when the domain only permits 0 and 1 |
| `--json atributos` | Maps `VARCHAR2` to `Json` when its contents match the [driver format](tipos.md) |

The column options apply only to Oracle. Repeat them for different fields as needed. Check the actual constraints first. The generator recognizes Boolean and JSON constraints created by AutoMigrate. Without these constraints or an explicit override, `NUMBER(1,0)` remains an integer, `RAW` maps to bytes and `VARCHAR2` maps to text.

- **Schema resolution.** Using `app.livros` binds the model to that schema. To choose the schema at runtime, use an unqualified table name and verify the connection resolves it correctly. PostgreSQL follows the search path. Oracle uses the current schema.
- **Identifiers.** Use unquoted SQL identifiers of at most 63 bytes beginning with an ASCII letter. A column named `type` becomes `type_` with `#[arara(column = "type")]`. The generator avoids field-name collisions and rejects virtual columns and names that require quoting.
- **Keys.** The table must have one non-null primary key column. The generator marks identities and PostgreSQL sequence-backed keys as `generated` only for `i64` keys. Review automatic `int4` keys, composite keys and computed columns manually.
- **Types.** Nullable columns produce `Option<T>`. PostgreSQL `uuid` and `jsonb` map to `Uuid` and `Json`. Types without a safe mapping, including `timestamptz` and LOBs, stop generation. Oracle `DATE` and `TIMESTAMP` with up to six fractional digits map to `NaiveDateTime`. Check precision on writes.
- **Numeric bounds.** Oracle integers with up to nine digits use `i32`. Ten to nineteen digits use `i64`. Identity keys use `i64`. Check the extremes of `NUMBER(19)` and identities without declared precision. `Decimal` supports up to 28 digits and a scale from 0 to 28. For unconstrained `numeric` or `NUMBER`, check that actual values fit. The generator adds warnings for these cases.

The generated model describes persistent columns. Add relationships, hooks, default handling and soft deletion as needed. Test writes in a disposable schema. Review the [AutoMigrate](automigrate.md) plan before applying changes to a legacy database.

## Tests

The first command runs without a database. The other two create and drop `aorm_gen4` and require a disposable schema, DDL privileges and the confirmation variable. Use a PostgreSQL connection whose default creation schema is `public`.

```sh
cargo test --locked -p arara-orm --all-features --bin arara-model
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --bin arara-model -- --ignored postgres
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --bin arara-model -- --ignored oracle
```

## References

- PostgreSQL [catalog attributes](https://www.postgresql.org/docs/current/catalog-pg-attribute.html) and [metadata functions](https://www.postgresql.org/docs/current/functions-info.html)
- Oracle [ALL_TAB_COLS](https://docs.oracle.com/en/database/oracle/oracle-database/19/refrn/ALL_TAB_COLS.html), [ALL_CONSTRAINTS](https://docs.oracle.com/en/database/oracle/oracle-database/19/refrn/ALL_CONSTRAINTS.html) and [reserved words](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/Oracle-SQL-Reserved-Words.html)
