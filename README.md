# Arara

**English** · [Português (Brasil)](README.pt-BR.md) · [Documentation](https://maquineh.github.io/arara/) · [Guides on GitHub](docs/README.md) · [Examples](examples) · [Upgrade to 1.0](docs/estabilidade.md)

Arara is a Rust web framework with Sinatra-style routes on top of Axum and Tower. Start with a single handler or generate a working API with a database schema, input validation, Keycloak permissions and TypeScript clients. The [ORM](docs/orm.md) also works in command-line tools and background workers.

```rust
use arara::{App, Json, Path};
use serde_json::json;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    App::new()
        .get("/hello/:name", |Path(name): Path<String>| async move {
            Json(json!({ "message": format!("Hello, {name}!") }))
        })
        .run("127.0.0.1:3000")
        .await
}
```

**Version 1.0.0** · Rust 1.89 or later · [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option

## Run an example

From the repository root, start the [minimal HTTP server](examples/hello.rs). It needs no database or credentials.

```sh
cargo run --locked --no-default-features --example hello
```

In another terminal, run `curl -i http://127.0.0.1:3000/ola/Ada`. The bundled example uses Portuguese route names and returns `{"mensagem":"Olá, Ada!"}` with an `X-Request-ID` header.

To explore a complete API, start the [in-memory product catalog](examples/portal.rs) and open the [developer portal](http://127.0.0.1:3110/portal). Search for an operation, copy its cURL example, or download the OpenAPI contract. The demo discards data when it exits.

```sh
cargo run --locked --no-default-features --features portal --example portal
```

![Arara developer portal showing the product resource, a GET request and links to client generation](docs/portal.png)

The screenshot shows the GraphQL-enabled demo. To run that version, replace `--no-default-features --features portal` with `--features platform`.

## Add Arara to a Rust project

To run the first snippet, save it as `src/main.rs` in a new Cargo project and add these dependencies. For a local checkout, use `path = "../arara"` in place of `git` and `tag`.

```toml
[dependencies]
arara = { git = "https://github.com/maquineh/arara.git", tag = "v1.0.0", default-features = false }
serde_json = "1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

Run `cargo run` and request `http://127.0.0.1:3000/hello/Ada`. Stop any other example listening on port 3000 first.

The [crates.io publishing workflow](docs/publicacao.md) has passed a dry run. Publication is pending. The planned package name is `arara-web`. The Rust import stays `arara`.

### Choose features

| Goal | Cargo features | Guide |
| --- | --- | --- |
| Routes, middleware and typed extractors | `default-features = false` | [HTTP example](examples/hello.rs) |
| Browser sessions and account linking | `auth`, enabled by default | [OpenID Connect](docs/login.md) |
| Connect directly to a database | `postgres`, `oracle` or both | [Drivers and pools](docs/bancos.md) |
| Use models and migrations | `orm` with a database driver | [Arara ORM](docs/orm.md) |
| Build a REST API with role checks and OpenAPI | `crud` with a driver | [CLI and CRUD](docs/cli.md) |
| Enable the generated application's integrations | `platform` with a driver | [Configuration](docs/cli.md) |

### Routes and middleware

Register handlers with `.get`, `.post`, `.put`, `.patch`, `.delete`, `.head` and `.options`. Paths accept `/users/:id`, `/files/*rest` and native Axum syntax. Use `.mount("/api", router)` to add a prefix or `.merge(router)` to keep existing paths.

Global filters run in registration order for requests and reverse order for responses. A `.before` filter can return an error response to stop the chain. An `.after` filter can modify the response. Use `.middleware` when you need to wrap `next.run(request).await`.

The default body limit is 2 MiB and the timeout is 30 seconds. Configure them with `.body_limit` and `.timeout`. Use `.cors_origin` for each trusted origin, `.fallback` for unknown routes and `.into_router()` for tests or a custom server. See the [HTTP tests](tests/http.rs) and [controllers and dependency injection](docs/controllers.md).

## Generate a product API

Install the CLI from this checkout. On Linux, the default generated application needs C and C++ compilers, Make, pkg-config, and development packages for OpenSSL and zlib. Ensure Cargo's binary directory is on your `PATH`.

```sh
cargo install --locked --path crates/arara-cli
arara new ../shop --db postgres --arara-path "$PWD"
cd ../shop
arara generate crud product name:string:min=2:max=120 price:i64:min=0 active:bool
cargo check
```

Choose `--db oracle` when creating the project to use Oracle. The generator writes editable Rust code in `src/api/`. It adds five operations, input validation, a migration plan and the documentation for each resource.

### Export contracts and generate TypeScript clients

Run these commands from the generated project. Export works without a running database, Redis, Vault or Keycloak. Match the server's public tenant, authentication and rate limit settings when exporting.

```sh
cargo run -- export openapi > openapi.json
cargo run -- export graphql > schema.graphql
arara sdk openapi --input openapi.json --out rest.ts
arara sdk graphql --input schema.graphql --out graphql.ts
```

The [SDK guide](docs/sdk.md) covers typed requests, bearer tokens, tenants and error handling. Generated CRUD GraphQL fields are read-only. You can also define a [custom GraphQL schema](docs/graphql.md).

### Prepare the database and start the server

Set the [database variables](docs/bancos.md) in the process environment. The generated `.env.example` documents the variables. The server does not load it automatically. Use a dedicated development schema.

```sh
cargo run -- plan
# Review the SQL before applying it.
cargo run -- migrate
ARARA_DEV_NO_AUTH=1 ARARA_PORTAL=1 ARARA_GRAPHQL=1 cargo run -- serve
```

Use this unauthenticated mode only on loopback, without a proxy or tunnel. Open [Swagger UI](http://127.0.0.1:3000/docs) or the [portal](http://127.0.0.1:3000/portal). In a second terminal, create a product and list the first page.

```sh
curl -i http://127.0.0.1:3000/products \
  -H 'Content-Type: application/json' \
  -d '{"name":"Coffee","price":1500,"active":true}'
curl 'http://127.0.0.1:3000/products?page=1&per_page=20'
```

A successful POST returns HTTP 201 and a generated ID. Use that ID in `GET`, `PUT` and `DELETE /products/{id}`. Invalid input produces field-level errors with HTTP 422.

For authenticated access, unset `ARARA_DEV_NO_AUTH`, set `ARARA_KEYCLOAK_ISSUER` and `ARARA_KEYCLOAK_AUDIENCE`, and grant `products:read`, `products:write` or `products:delete` as needed. Configure `ARARA_KEYCLOAK_CLIENT_ID` if the role-bearing client differs from the audience. Your application must enforce ownership rules. The [portal](docs/portal.md) is public when enabled.

## Work with existing databases

[Arara ORM 0.4.1](crates/arara-orm) runs independently of the web framework. To use it in a separate crate, add the dependency below.

```toml
[dependencies]
arara-orm = { git = "https://github.com/maquineh/arara.git", tag = "v1.0.0", default-features = false, features = ["postgres"] }
```

The [model generator](docs/gerador.md) reads table metadata. From the Arara workspace, set the driver environment variables and replace the example table with one you can inspect.

```sh
cargo run --locked -p arara-orm --bin arara-model -- postgres public.livros --name Livro
```

Review the model before use. The [catalog walkthrough](docs/catalogo.md) covers hooks, batches, soft deletion and nested preloads. The [inventory API](docs/api-orm.md) shows how to update stock and record a movement in one transaction.

## Explore the platform

| Build or operate | Start here |
| --- | --- |
| Identity | [OIDC login and account linking](docs/login.md) · [Keycloak RBAC](docs/keycloak.md) · [Tenants](docs/tenants.md) · [Vault](docs/vault.md) · [Audit](docs/audit.md) |
| HTTP and streaming | [Gateway](docs/gateway.md) · [gRPC](docs/grpc.md) · [WebSockets and SSE](docs/realtime.md) · [Redis](docs/redis.md) · [Rate limits](docs/rate-limit.md) |
| Background processing | [Jobs](docs/jobs.md) · [Cron](docs/cron.md) · [Kafka and RabbitMQ](docs/durable.md) · [Outbox](docs/outbox.md) |
| Distributed workflows | [Sagas](docs/saga.md) · [CQRS and event sourcing](docs/cqrs.md) · [Discovery](docs/discovery.md) · [Resilience](docs/policies.md) |
| Deployment | [Docker Compose](docs/docker.md) · [Kubernetes and Helm](docs/kubernetes.md) · [Operator](docs/operator.md) · [Istio and mTLS](docs/mesh.md) |
| Operations | [Arara Admin](docs/admin.md) · [Metrics and tracing](docs/observability.md) · [Load tests](docs/carga-integrada.md) |

For a local identity demo, run `cargo run --locked --example login -- --demo` and open [127.0.0.1:3000](http://127.0.0.1:3000). Sign in with Aurora, link Rio, sign out and sign in with Rio. The local account ID should stay the same.

## Verification and release status

```sh
cargo test --locked --workspace --all-features
cargo test --locked --manifest-path operator/Cargo.toml
```

The [1.0.0 validation report](docs/validacao.md) separates local tests from tests that require external services. The Operator was tested against a simulated Kubernetes API. Validation against a live [Oracle 19c server](docs/oracle19c.md) is pending.

See the [full documentation](docs/README.md) for setup instructions, compatibility guarantees and the release procedure.
