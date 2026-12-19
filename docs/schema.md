# Per-tenant schemas and pagination

**English** · [Português (Brasil)](pt-BR/schema.md) · [All guides](README.md)

Use `db.schema("loja_a")?` to get a view of the same pool with schema-qualified table names. Arara generates SQL such as `SELECT ... FROM loja_a.pedidos`. Calls leave the connection's `search_path` and `CURRENT_SCHEMA` unchanged. When switching tenants, create another view from `Database`.

## Choose a schema based on permissions

The application must authorize access to the tenant before querying the database. Map the authenticated identity to a trusted list of schemas. Use distinct, canonical names according to the database's naming rules. The syntax check in `schema` prevents SQL fragments in the name. The application remains responsible for checking and granting access. Never use an HTTP header, subdomain, or URL parameter directly as a schema name.

```rust
use arara_orm::{Database, Error, Model, Page, Result, Schema};

#[derive(Model)]
#[arara(table = "pedidos")]
pub struct Pedido {
    pub id: i64,
    pub status_pedido: String,
}

pub fn selecionar(db: &Database, autorizado: u32) -> Result<Schema> {
    match autorizado {
        1 => db.schema("loja_a"),
        2 => db.schema("loja_b"),
        _ => Err(Error::Invalid("locatário indisponível")),
    }
}

pub async fn abertos(loja: &Schema, pagina: u64) -> Result<Page<Pedido>> {
    loja.model::<Pedido>()
        .filter("status_pedido", "aberto")
        .order_desc("id")
        .paginate(pagina, 25).await
}

pub async fn aprovar(loja: &Schema, id: i64) -> Result<()> {
    loja.transaction(async |tx| {
        let n = tx.model::<Pedido>().filter("id", id)
            .filter("status_pedido", "aberto")
            .update("status_pedido", "aprovado").await?;
        if n != 1 { return Err(Error::NotFound); }
        Ok(())
    }).await
}
```

When using the framework, replace `arara_orm` with `arara::orm` and add `crate_path = "arara::orm"` to the struct attribute. In your handler, receive Arara's shared `Database`, authorize the request, and look up the corresponding schema view.

## What the scope covers

- A schema identifier can be up to 63 bytes long. It must start with an ASCII letter and contain only letters, digits, and underscores. `Schema` rejects models whose table declaration hardcodes a schema. Check your database version's limits.
- Model operations, joins, batch writes, preloads, cascading writes, and savepoints inherit the scope. Build subqueries with the same executor.
- `Executor::run` sends handwritten SQL unchanged. Use least-privilege credentials and the database's access controls for additional restrictions. If each tenant requires separate credentials, configure separate pools.
- Provision schemas and run migrations outside the request path. The ORM does not create schemas, users, or permissions. Once the schemas exist, `db.schema("loja_a")?.plan_migration::<Pedido>().await?` reads the catalog and `auto_migrate::<Pedido>()` applies additive DDL in the same scope. Use models with unqualified table names. See the [multi-tenancy guide](tenants.md). For versioned migrations, choose deployment scripts and history tables appropriate for each schema.

## Paginated results

`paginate(1, 25)` requests the first page. The `page` parameter starts at 1, and `per_page` ranges from 1 to 1,000. The returned `Page<M>` provides `items`, `page`, `per_page`, `total`, `total_pages`, `has_next()`, and `has_previous()`. An empty result set has zero pages. A page beyond the end returns an empty list. Avoid combining `paginate` with `limit`, `offset`, or row locking.

The ORM counts rows using the query's filters, including its soft-delete scope. It then fetches only the requested page, skipping the fetch if the count shows that the page is empty. The ORM adds primary keys to the sort order as needed to break ties. Concurrent changes between the two queries can change which rows are visible. For a stable view, select an appropriate transaction isolation level in the database.

A one-to-many join counts every resulting row, including repeated parents. To count parents and load children in batches, use `preload` before `paginate`. PostgreSQL uses LIMIT and OFFSET. Oracle uses OFFSET and FETCH NEXT.

The [isolation test](../crates/arara-orm/tests/schema_page.rs) checks two PostgreSQL schemas with the same key and different values. The Oracle test uses the test user's schema. Grant the account DDL privileges and choose a username that is a simple SQL identifier.
