# Inventory management with Arara and Arara ORM

**English** · [Português (Brasil)](pt-BR/api-orm.md) · [All guides](README.md)

The [sample API](../examples/orm_api.rs) demonstrates CRUD for categories and products, batch loading of categories, and an inventory adjustment that performs two writes in one transaction. The API listens on `127.0.0.1:3103` without authentication. Use a development database and keep the port local.

## Run the example

Choose a database and configure the [connection pool variables](bancos.md) for a dedicated schema. The example needs permission to create tables, foreign keys, identity columns, and indexes. It does not load `.env` files automatically.

| Database | Shell setting | Connection requirements |
| --- | --- | --- |
| PostgreSQL | `export ARARA_ORM_BACKEND=postgres` | `ARARA_POSTGRES_URL` and, if needed, `ARARA_POSTGRES_CA` |
| Oracle | `export ARARA_ORM_BACKEND=oracle` | `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD`, `ARARA_ORACLE_DSN`, and an installed Oracle Client |

Run these commands in Bash from the project root. The `orm` feature provides the models and the integration helper. The second feature selects the driver.

```sh
cargo run --locked --no-default-features --features "orm,$ARARA_ORM_BACKEND" --example orm_api -- status
cargo run --locked --no-default-features --features "orm,$ARARA_ORM_BACKEND" --example orm_api -- up
cargo run --locked --no-default-features --features "orm,$ARARA_ORM_BACKEND" --example orm_api -- serve
```

The `status` command checks migration history and may initialize the `arara_api_migrations` table. The `up` command applies pending versions only. Version 201 creates `arara_api_categorias`, version 202 creates `arara_api_produtos` and its index, and version 203 creates `arara_api_movimentos`. The server requires all three versions. At startup, `serve` checks the migration history and leaves the business tables unchanged.

**Rolling back the schema deletes data.** The `down` command removes the latest applied version, including the corresponding table. Stop the server and verify the target database first. Oracle DDL commits implicitly. Read the [migration guide](migrations.md) before repairing an interrupted migration.

## Try the endpoints

Open another terminal and use the IDs returned by the first two POST requests. The following script requires `curl` and `jq` and assumes a fresh schema.

```sh
api=http://127.0.0.1:3103
categoria=$(curl -fsS "$api/categorias" -H 'Content-Type: application/json' \
  -d '{"nome":"Papelaria"}' | jq -er '.id')
produto=$(curl -fsS "$api/produtos" -H 'Content-Type: application/json' \
  -d "{\"nome\":\"Caderno\",\"categoria_id\":$categoria,\"preco_centavos\":1590}" | jq -er '.id')

curl -fsS "$api/produtos?limite=10&inicio=0" | jq
curl -i "$api/produtos/$produto/movimentos" -H 'Content-Type: application/json' \
  -d '{"referencia":"NF-001","delta":10}'
curl -i "$api/produtos/$produto/movimentos" -H 'Content-Type: application/json' \
  -d '{"referencia":"NF-001","delta":10}'
curl -fsS "$api/produtos/$produto" | jq
curl -fsS "$api/produtos/$produto/movimentos" | jq
```

The first adjustment returns HTTP 201 and a stock level of 10. Repeating the request returns HTTP 409 because the reference must be unique for each product. The stock level stays at 10 and the history contains a single entry. To reduce stock, send a negative `delta` and a new reference.

| Method and path | Behavior |
| --- | --- |
| GET and POST `/categorias` | List categories or create one with `nome` |
| GET, PUT, and DELETE `/categorias/:id` | Retrieve or rename a category, or remove one that has no references |
| GET and POST `/produtos` | List products with their categories or create one with `nome`, `categoria_id`, and `preco_centavos` |
| GET, PUT, and DELETE `/produtos/:id` | Retrieve a product, replace its details, or remove one with no stock movements |
| GET and POST `/produtos/:id/movimentos` | Retrieve the stock history or record an adjustment using `referencia` and `delta` |

List endpoints accept `limite` from 1 to 100, defaulting to 25, and `inicio` as a zero-based offset. They order rows by primary key. Invalid business data returns 422 and missing records return 404. Integrity conflicts and insufficient stock return 409. Successful deletion returns 204.

## Integration details

- `App::new().orm(db)` injects the shared pool. Each handler receives `Extension<Database>` and accesses the ORM through `arara::orm`. The `#[arara(crate_path = "arara::orm")]` attribute directs the macro-generated code to this re-export.
- `Produto.categoria` carries `#[arara(skip)]`. The list handler fetches products, then uses `preload_belongs_to` to load all categories for that page in one additional query. It matches the results to products in their original order.
- Stock starts at zero. A product PUT uses `FOR UPDATE` and preserves the stock level. A movement POST locks the same row, validates the balance, performs the UPDATE, and inserts the movement before committing. If the second write fails, the transaction rolls back the first.
- The integration works independently of login. In an authenticated application, protect write endpoints and configure per-user authorization before exposing the API.

## Test against a disposable database

The [HTTP test](../tests/orm_api.rs) sends in-process requests to the real router using a live connection to the selected database. It applies and rolls back all three versions, leaving the history table in place. The test requires `ARARA_ORM_TEST=1`, a dedicated temporary schema, and all versions pending. After a failure, discard the test schema before retrying.

```sh
ARARA_ORM_TEST=1 cargo test --locked --no-default-features --features orm,postgres --test orm_api -- --ignored postgres_http
ARARA_ORM_TEST=1 cargo test --locked --no-default-features --features orm,oracle --test orm_api -- --ignored oracle_http
```

The test covers two concurrent stock deductions, a duplicate reference, insufficient stock, pagination, and an attempt to change stock through the product details endpoint.
