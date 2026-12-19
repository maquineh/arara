# Arara CLI

**English** · [Português (Brasil)](pt-BR/cli.md) · [All guides](README.md)

Use `arara new` to create a Rust project and `arara generate crud` to add an API. You can generate files without connecting to a database, Redis, or Keycloak. The installed package contains only the CLI. The generated project pulls in the framework and ORM as dependencies.

## Install the CLI and create your first API

Run these commands from the repository root with Rust 1.89 or later. Add Cargo’s binary directory to your `PATH`. To build the platform on Linux, install C and C++ compilers, Make, pkg-config, and the OpenSSL and zlib development packages.

```sh
cargo install --locked --path crates/arara-cli
arara --version
arara new loja
cd loja
arara generate crud produto nome:string:max=120 preco:i64:min=0 ativo:bool
cargo check
```

The current checkout of `main` generates an English `README.md` and a Brazilian Portuguese `README.pt-BR.md` for each project. The original v1.0.0 tag predates the bilingual templates.

Choose a new directory. The CLI refuses to overwrite an existing project. PostgreSQL is the default database. For Oracle, use `arara new estoque --db oracle`. You can see the selected provider in `Cargo.toml` and `src/main.rs`.

| Framework source | Example |
| --- | --- |
| Absolute path to the checkout used to install the CLI | `arara new loja` |
| Another local checkout | `arara new loja --arara-path ../arara` |
| Git tag `v1.0.0` | `arara new loja --git` |
| Public package once published on crates.io | `arara new loja --registry` |

If the original checkout is no longer available, a CLI installed from source falls back to the Git dependency. The CLI packaged for crates.io defaults to `arara-web`. See the [distribution guide](publicacao.md). To share an application across machines, use `--git` or adjust the path in `Cargo.toml`. Git needs access to the private repository, including in CI. Generate and commit the application’s `Cargo.lock`.

The CLI also creates `Dockerfile`, `compose.yaml`, `.dockerignore`, and examples for [controllers](controllers.md) and [jobs](jobs.md). The [Docker guide](docker.md) explains the additional build context needed to compile the project in a container. The `jobs` profile includes RabbitMQ and a worker.

## Configure the database and test locally

Export the variables listed in `.env.example`. The application reads its process environment. For PostgreSQL, set `ARARA_POSTGRES_URL`. For Oracle, set `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD`, and `ARARA_ORACLE_DSN` and configure Oracle Client. See [connections, TLS, and connection pools](bancos.md).

Use a disposable development database. Run `cargo run -- plan` and review the SQL before running the following commands. Unauthenticated mode works only on loopback. Never expose it through a proxy, port forwarding, or a tunnel.

```sh
cargo run -- migrate
ARARA_DEV_NO_AUTH=1 cargo run -- serve
```

In a second terminal, create a product and list the products.

```sh
curl -i http://127.0.0.1:3000/produtos \
  -H 'Content-Type: application/json' \
  -d '{"nome":"Café","preco":1500,"ativo":true}'
curl -i 'http://127.0.0.1:3000/produtos?page=1&per_page=20'
```

The POST returns 201 with the new `id`. A price of `-1` returns 422. Use the `id` to retrieve a product, replace it with PUT, or delete it with DELETE. The server checks for pending schema changes at startup. Review the [AutoMigrate limitations](automigrate.md) before changing the schema. Use [versioned migrations](migrations.md) to add required fields to existing tables, change data, or define relationships.

To rebuild on every change, use [`arara dev`](dev.md) in place of `cargo run -- serve`. Apply DDL separately. When enabling [multi-tenancy](tenants.md), configure authentication and roles before starting the server. Replicas can share a [Redis rate limit](rate-limit.md). Each resource also exposes [WebSocket and SSE endpoints](realtime.md).

## Define resources

```sh
arara generate crud cliente nome:string:min=2:max=100 email:email
arara generate crud item_pedido codigo:i64 quantidade:i64:min=1 --table itens_pedido
```

Use `snake_case` names with lowercase ASCII letters, digits, and underscores. Start each identifier with a letter and keep it within 30 characters. The default table name appends `s` to the resource name. Use `--table` to specify a different table and route, such as `/itens_pedido`. The CLI rejects reserved identifiers and names that conflict with generated types. It adds the `id` field automatically.

| Type | Rules |
| --- | --- |
| `string` | 1 to 255 characters by default. Set `min` and `max` between 1 and 1000 |
| `email` | ASCII address of 5 to 254 characters. You can further restrict its length |
| `i64` | Signed 64-bit integer. Both `min` and `max` are inclusive |
| `bool` | `true` or `false`. Numeric bounds do not apply |

Each module in `src/api/` contains the model, input DTO, [validation rules](validation.md), and [OpenAPI description](swagger.md). POST and PUT require every DTO field and reject unknown fields. To customize the rules, edit the module and keep `Validate` and `RESOURCE` in sync. The CLI preserves existing modules and refuses to update a manually edited `src/api/mod.rs`. The generated registry connects the resources to the server and migrations.

## Run with authentication

By default, the application requires a [Keycloak access token](keycloak.md). Set `ARARA_KEYCLOAK_ISSUER`, `ARARA_KEYCLOAK_AUDIENCE`, and, if necessary, `ARARA_KEYCLOAK_CLIENT_ID`. Unset `ARARA_DEV_NO_AUTH`. To enable the [Redis cache](redis.md), set `ARARA_REDIS_URL` and choose an environment-specific prefix. Run `cargo run -- serve`.

| Operation | Success response | Client role |
| --- | --- | --- |
| `GET /produtos` | 200 with up to 100 items per page | `produtos:read` |
| `GET /produtos/{id}` | 200 with the record | `produtos:read` |
| `POST /produtos` | 201 with the new record | `produtos:write` |
| `PUT /produtos/{id}` | 200 with the updated record | `produtos:write` |
| `DELETE /produtos/{id}` | 204 with no body | `produtos:delete` |

The default address is `127.0.0.1:3000`. Override it with `ARARA_BIND`. The generated application exposes [Swagger UI](http://127.0.0.1:3000/docs) and [OpenAPI](http://127.0.0.1:3000/openapi.json) publicly. For internal APIs, restrict these paths at the proxy or through middleware.

## Add your own routes

In the generated project, `api::register` returns an `arara::crud::Application`. To serve the CRUD API alongside your own routes, call `into_app` in the server startup branch or supply explicit options as shown below. The example assumes the same `db` as the generated `main.rs` and a migrated schema. Keep handling `plan` and `migrate` through `app.run(db).await` so the schema commands remain available.

```rust
let app = api::register(arara::crud::Application::new("loja"));
let auth = arara::keycloak::Keycloak::from_env()?;
let cache = arara::cache::RedisCache::from_env().await?;
let options = arara::crud::Options::from_env()?;
let http = app.into_app_with(db, auth, cache, options)
    .get("/health", || async { "ok" });
http.run("127.0.0.1:3000").await?;
```

To keep all three commands and inject services into the same server, see [Application::with_app](controllers.md). The permission filter applies to the generated routes. In this example, `/health` is public. To protect a custom handler, see the [role filter](keycloak.md). Follow the [application test guide](testes-api.md) to verify the entire workflow.

## Upgrade to 1.0

Follow the [upgrade guide](estabilidade.md) to load secrets before Tokio starts and enable offline exports with `cargo run -- export openapi` and `cargo run -- export graphql`. The [SDK guide](sdk.md) covers `arara sdk openapi` and `arara sdk graphql`.

Update the project dependency to `v1.0.0` or use the corresponding local checkout. Reinstall the CLI, review changes to `Cargo.lock`, and run `cargo test`. Updating the CLI leaves previously generated files intact. To review template changes, generate a separate project and compare `src/main.rs`, `.env.example`, `Cargo.toml`, and `compose.yaml`.

New projects include `default = ["platform"]` and `platform = ["arara/platform"]` under `[features]`. Add these entries to existing projects while keeping your other features and the dependency that enables `crud` and your database driver. To build without the platform, run `cargo build --no-default-features` and disable the options that require it. The CLI, framework, and generated projects now require Rust 1.89. The ORM has its own manifest.

The `serve` command configures platform integrations automatically. When building your own server, you can enable `gateway`, `grpc`, `durable`, `outbox`, `saga`, `saga-sql`, `graphql`, `flags`, and `cqrs` individually on the `arara` crate.

| Setting | Effect |
| --- | --- |
| `ARARA_AUDIT=1` | Enables [auditing](audit.md) for all three commands. The server requires `ARARA_AUDIT_KEY` |
| `ARARA_VAULT_PATH` | Loads [secrets](vault.md) before opening connections. Configure the Vault address and an authentication method |
| `ARARA_PORTAL=1` | Registers the [developer portal](portal.md) and public contracts |
| `ARARA_SAGA_SQL=1` | Enables the [distributed saga journal](saga.md) on the write database. You can set `ARARA_SAGA_SCHEMA`. Leave `ARARA_SAGA_PATH` unset |
| `ARARA_EVENT_STORE=1` | Registers `Inject<EventStores>` for access to each tenant’s streams. Single-tenant mode without a separate schema also registers `Inject<EventStore>`. See [CQRS](cqrs.md) |
| `ARARA_GRAPHQL=1` | Registers `POST /graphql` for read access to generated resources. For application-specific operations, see [GraphQL](graphql.md) |
| `ARARA_FLAGS` and `ARARA_RESILIENCE` | Configure [feature flags and call policies](policies.md). In `serve`, platform handlers can request `Inject<Flags>` |
| `ARARA_ADMIN_CLUSTER=1` | Enables the [instances tab](admin.md) with `ARARA_ADMIN=1` and `ARARA_REDIS_URL`. Use a separate prefix for each environment |
| `ARARA_GRPC_CLIENT_CA` and `ARARA_MTLS_*` | Configure [mTLS](mesh.md) separately for the gRPC server and outbound HTTP calls to services in the catalog |
| `ARARA_GATEWAY_ROUTES` | Mounts routing rules under `/gateway/`. Also configure origins in the [service catalog](gateway.md) |
| `ARARA_GRPC_BIND` | Starts the [gRPC server](grpc.md) with a dedicated token. TLS is mandatory outside loopback |
| `ARARA_DURABLE_BACKEND` | Registers `Inject<DurableBus>` with [Kafka or RabbitMQ](durable.md) |
| `ARARA_OUTBOX=1` | Adds `arara_outbox`, `arara_outbox_due`, and `arara_inbox` to `plan` and `migrate`. In `serve`, it requires a configured broker and dispatches [CRUD events](outbox.md) |
| `ARARA_SAGA_PATH` | Opens the specified journal, registers `Inject<SagaStore>`, and makes [sagas](saga.md) available in the dashboard |

During upgrades, use the same database, tenant, SQL saga, Event Store, and Outbox settings for `plan`, `migrate`, and `serve`. The event tables are `arara_streams`, `arara_events`, and `arara_views`. The shared journal uses `arara_sagas_v2`. Review the SQL in a test environment before applying it in production. Switching saga backends does not automatically transfer existing SQLite files.

Reserve `/health/live` for process liveness checks and `/health/ready` for database readiness checks. The latter has two seconds to start and roll back a transaction. It returns 503 on failure. Neither check reports broker health. See the [deployment guide](kubernetes.md) for the files under `deploy/kubernetes` and `deploy/helm/arara`.

### Integrations available since v0.7

The `crud` feature includes admin support. `Application::run` configures services when you run `serve`. Local HTTP metrics collection starts automatically. External destinations depend on your environment settings. Applications that manage their own lifecycle can still use `into_app_with`. Macros require no feature flags. The standalone modules are `cron`, `events`, `discovery`, `observability`, and `admin`.

| Variable or method | Behavior |
| --- | --- |
| `ARARA_ADMIN=1` | Enables the [dashboard](admin.md) with Keycloak. Reserve the `/admin` prefix |
| `ARARA_METRICS_TOKEN` and `ARARA_OTLP_ENDPOINT` | Independently enable [metrics at `/metrics` and trace export](observability.md) |
| `ARARA_SERVICES` or `ARARA_DISCOVERY_URL` | Registers `Inject<Discovery>`. To advertise this API in the Redis registry, also set `ARARA_SERVICE_NAME` and `ARARA_SERVICE_URL` |
| `ARARA_EVENT_BUS_URL` | Registers `Inject<EventBus>` and publishes CRUD changes after a successful write. Use a unique prefix for each application and environment |
| `Application::schedule` | Registers tasks in `serve`. The template uses `ARARA_DB_CHECK_CRON` for an optional database check |
| `ARARA_CRON_REDIS_URL` and `ARARA_CRON_PREFIX` | Coordinate a single reservation across instances for each scheduled run |

In `serve`, handlers can also receive `Inject<Scheduler>` and `Inject<Observability>`. On SIGINT or SIGTERM, the server allows up to three seconds for connections to drain, deregisters the service, stops tasks and the event bridge, and requests an export of pending spans. Streaming clients must reconnect.

New projects include the `macros`, `discovery`, `events`, `cron`, and `admin` examples. Run them with `cargo run --example NOME`, replacing the placeholder with the example name. Each feature guide covers its configuration.
