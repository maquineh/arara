# End-to-end CLI tests

**English** · [Português (Brasil)](pt-BR/testes-api.md) · [All guides](README.md)

This test uses a generated application, an empty test database, Redis, and a local Keycloak process. It generates random credentials for seven service accounts, starts the issuer on loopback, imports a disposable realm, obtains access tokens via `client_credentials`, and shuts down the server when finished.

## Prerequisites

Use Linux, Rust with Cargo, Python 3.10 or later, Java 21, and a freshly unpacked Keycloak distribution. The test ran with Keycloak 26.4.2. Set `KEYCLOAK_HOME` to the distribution directory containing `bin/kc.sh`. The [script](../tests/keycloak_e2e.py) copies the files to a temporary directory and skips `data`. Avoid installations configured with existing data or access to external services.

Set up a **disposable** PostgreSQL database with DDL privileges and a test Redis instance. Follow the [database configuration guide](bancos.md) for `ARARA_POSTGRES_URL` and `ARARA_POSTGRES_CA`. Set `ARARA_REDIS_URL`. The test creates tables and leaves the schema in place for inspection. Use a fresh database for each run. Cache keys have a random prefix and expire automatically.

## Build the executable

Run the commands from the Arara repository root. Installing the CLI from a local path makes it reference this checkout. The commands keep the generated project in a temporary directory.

```sh
cargo install --locked --path crates/arara-cli
work=$(mktemp -d)
arara new "$work/loja" --db postgres
(
  cd "$work/loja" || exit 1
  arara generate crud produto nome:string:min=2:max=120 preco:i64:min=0 ativo:bool
  arara generate crud cliente nome:string email:email
  arara generate crud categoria nome:string:max=80
  cargo fmt --check
  cargo clippy -- -D warnings
  cargo build --locked --target-dir "$work/target"
)
ARARA_CLI_E2E=1 python3 tests/keycloak_e2e.py "$work/target/debug/loja"
```

The [HTTP test](../tests/cli_e2e.py) runs `plan` and `migrate`. It checks that pending DDL blocks startup, the second migration makes no changes, the issuer is required, and unauthenticated mode is rejected outside loopback. It then starts three API processes in sequence to check the following scenarios.

| Scenario | Expected result |
| --- | --- |
| Swagger UI and OpenAPI contract | Local assets are accessible, the DTO excludes `id`, and the contract specifies limits and roles per method |
| Missing token or token issued for another audience | 401 with a Bearer challenge |
| Reader, client without roles, or resource without a grant | Unauthorized operations return 403 before reading the body or cache |
| Invalid DTO values | 422 with field-level errors |
| Authorized CRUD | Creation returns 201 and an ID, reads and updates return 200, deletion returns 204, and the next lookup returns 404 |
| Redis available | MISS followed by HIT, per-user isolation, and invalidation of items and pages after writes |
| Redis unavailable | Database reads with BYPASS and the same access checks |
| Local development without authentication | No Bearer requirement in the contract, email validation enabled, and caching disabled |

Generate the Oracle variant with `--db oracle`. The binary compiled in the same environment. To validate it against a live database, use Oracle Client and a disposable schema as described in the [Oracle guide](oracle-orm.md).

## Two replicas, two tenants, and four event connections

To include the isolation and distribution tests, use the PostgreSQL application built above. Start with another empty disposable database. Install `aiohttp` 3.x in an isolated Python environment and create two empty schemas owned by the test user.

```sql
CREATE SCHEMA loja_a;
CREATE SCHEMA loja_b;
```

Replace the previous Keycloak script invocation with the following command. Keep the database, Redis, and Keycloak distribution environment variables set.

```sh
ARARA_CLI_E2E=1 ARARA_TENANT_E2E=1 python3 tests/keycloak_e2e.py "$work/target/debug/loja"
```

This run covers the original contract, the [two-process test](../tests/tenant_e2e.py), and the [protected streams test](../tests/streams_e2e.py). The reader can access only tenant `acme`. The writer can access `acme` and `bravo`. The test compares cached values and records with identical IDs across tenants, attempts an unauthorized tenant switch, and exhausts a quota across two replicas. The event test uses two connections per protocol, one authenticated with a Bearer token and one with a ticket. It verifies that neither receives a change made by the same user in a different tenant.

The [Admin test](../tests/admin_e2e.py) also checks that unauthenticated mode prevents the dashboard from starting, reader and operator tokens respect client roles, and the metrics scraping secret remains separate from administrative access. The scheduler opens a test transaction and rolls it back.

The [distributed test](../tests/distributed_e2e.py) uses the configured Redis instance and two replicas of the generated API. It alternates between the two processes to create, update, and delete products. Four SSE connections verify ten deliveries with no duplicates or cross-tenant leaks.

## Gateway, Outbox, and Operations

The basic suite includes the [gateway test](../tests/gateway_e2e.py). It starts the API and a local upstream, checks forwarding, the HTTP method, Bearer authentication, and Keycloak roles, then reads the dashboard counters.

To add the [Outbox test](../tests/platform_e2e.py), prepare another empty test database, the two schemas from the previous section, and a disposable RabbitMQ vhost. Install `pika` in the Python environment and make `psql` available on `PATH`. Point `ARARA_RABBITMQ_TEST_URL` at the local AMQP vhost. Configure `PGHOST`, `PGPORT`, `PGUSER`, `PGDATABASE`, authentication, and libpq TLS settings so `psql` uses the same database and user as the API. The test uses an additional randomly named schema, modifies a constraint, and simulates a permanent failure in the test data.

```sh
export ARARA_CLI_E2E=1 ARARA_TENANT_E2E=1 ARARA_OUTBOX_E2E=1
python3 tests/keycloak_e2e.py "$work/target/debug/loja"
```

The basic suite also runs the [GraphQL test](../tests/graphql_e2e.py). With two tenants, it checks partial query results, pagination, role-based denials, an invalid audience, and an attempted tenant switch. The Outbox test also enables the Event Store and verifies the planned tables. The last step uses the SQL journal and three servers sharing a Redis instance. Use a test database account with permission to create schemas.

To include the [browser test](../tests/admin_browser.py) in the same run, execute the block below **before** starting the suite. Install `playwright` and `grpcio` in the Python environment. Install Playwright's Chromium or set `CHROMIUM_BIN` to the path of a local browser.

```sh
(cd "$work/loja" && cargo build --locked --example saga --target-dir "$work/target")
cargo build --locked --no-default-features --features saga-sql,postgres --example saga_sql --target-dir "$work/target"
export ARARA_SAGA_SQL_EXAMPLE="$work/target/debug/examples/saga_sql"
export ARARA_CLUSTER_SCREENSHOT="$work/target/instancias.png"
export ARARA_ADMIN_BROWSER=1
export ARARA_SAGA_EXAMPLE="$work/target/debug/examples/saga"
export ARARA_ADMIN_SCREENSHOT="$work/operacoes.png"
```

The test requires a rollback if the event write fails. It checks that after the API restarts with the broker available, delivery resumes with the original ID. The retry endpoint rejects readers, operators without the additional role, and requests without confirmation. Chromium exercises the saga filter, cancellation and confirmation of retries, four viewport widths, and dashboard sign-out.
