# Product catalog with Arara ORM

**English** · [Português (Brasil)](pt-BR/catalogo.md) · [All guides](README.md)

The [catalogo example](../crates/arara-orm/examples/catalogo.rs) runs in a terminal. It previews SQL for three models, lets you apply the schema separately, then inserts and queries products inside a transaction that rolls back at the end. It needs no HTTP server.

## Choose a database

Use a dedicated development schema and follow the [driver setup guide](bancos.md). The `up` command requires permission to create tables and, on Oracle, a tablespace quota. All three tables must be empty before you run `demo`. The process reads its configuration from environment variables.

### PostgreSQL

Set `ARARA_POSTGRES_URL` and, if necessary, `ARARA_POSTGRES_CA`. Run these commands from the workspace root.

```sh
cargo run --locked -p arara-orm --example catalogo -- postgres
cargo run --locked -p arara-orm --example catalogo -- postgres up
cargo run --locked -p arara-orm --example catalogo -- postgres plan
cargo run --locked -p arara-orm --example catalogo -- postgres demo
```

### Oracle

Configure the [Oracle Client](oracle-orm.md), `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD` and `ARARA_ORACLE_DSN`.

```sh
cargo run --locked -p arara-orm --no-default-features --features oracle --example catalogo -- oracle
cargo run --locked -p arara-orm --no-default-features --features oracle --example catalogo -- oracle up
cargo run --locked -p arara-orm --no-default-features --features oracle --example catalogo -- oracle plan
cargo run --locked -p arara-orm --no-default-features --features oracle --example catalogo -- oracle demo
```

## What to check

1. **Review the initial plan.** The default action, `plan`, reads the database catalog without changing the schema. In an empty schema, expect three statements to create `demo_categorias`, `demo_produtos` and `demo_variantes`.
2. **Create the tables.** The `up` action calls `auto_migrate` for each model. The next `plan` should report `Comandos pendentes = 0`. The calls are independent, so a failure can leave the first tables in place. Check the schema before retrying.
3. **Inspect the batch inserts.** The demo creates the category Papelaria (stationery). The `before_create` hook trims each product name and rejects empty names. The example inserts three variants in batches of up to two rows, using manually assigned keys.
4. **Verify soft deletion.** The example sets `excluido_em` on Caneta (pen). The `only_deleted()` query counts one product. When the example loads Papelaria with its products and variants, it checks that only Caderno (notebook) and its two colors appear.
5. **Restore the product.** After `restore()`, the nested query includes Caneta and its black variant again. The example rolls back its data changes. The tables created by `up` remain available for another run.

The executable prints the following lines in Portuguese.

```text
Após excluir Caneta, o preload retornou apenas Caderno e suas duas variantes.
Papelaria / Caderno / azul, verde
Papelaria / Caneta / preta
Demonstração concluída e transação revertida.
```

Preloading uses `categoria_id` and `produto_id` to match rows. Add constraints and indexes through [versioned migrations](migrations.md) to enforce referential integrity and support lookups in the database.
