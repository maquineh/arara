# Arara 1.0.0 validation

**English** · [Português (Brasil)](pt-BR/validacao.md) · [All guides](README.md)

**310 Rust tests passed in the main workspace and 7 passed in the Operator.** In the main suite, 268 tests passed locally and 42 passed in integration runs. The remaining 21 tests require [Oracle 19c and OCI](oracle19c.md). The Oracle driver, contract tests, probe, and a generated API using that driver all compiled. The tests did not connect to a live Oracle instance. The counts exclude repeated runs with other feature combinations.

| Integration | Result |
| --- | --- |
| PostgreSQL 17.12 with TLS | 29 tests, including audit isolation by tenant and rollback when writing the audit trail fails |
| Redis, RabbitMQ, and Kafka | 8, 2, and 1 tests respectively. The jobs scenario also ran over TLS |
| OIDC and Compose | 1 discovery test covering four issuers and 1 configuration test covering both drivers |
| Generated application | 202 HTTP checks with Keycloak 26.4.2, including equivalence between the portal and offline exports. Local WebSocket and SSE delivery and cross-instance delivery with Redis |
| [SDKs](sdk.md) | TypeScript 5.9.3 in strict mode and Node.js 24. CRUD and GraphQL reads over HTTP with PostgreSQL. GraphQL mutations and SSE with a mock Fetch implementation |
| [Vault](vault.md) | Local Vault 1.20.4 with TLS and KV v2, a restricted token, migration, POST, GET, auditing, and metrics. Kubernetes login with a simulated response |
| [Portal](portal.md) | Chromium at widths of 320, 390, 860, and 1,420 px. Search, copy, navigation, contract downloads, and a GraphQL query |
| [Operator](operator.md) | 7 tests against a simulated Kubernetes API and resource validation with kubeconform |
| Helm and mTLS | 26 valid resources, four Istio policies, and HTTP and gRPC tests with client and server certificates |
| [Load testing](carga-integrada.md) | 18,432 measured requests without failures and 4,816 writes matched to the SQL audit trail. Short runs over loopback |
| [Distribution](publicacao.md) | Cargo verified 6 packages, which an isolated application then consumed. The crates.io dry run completed. Publishing to crates.io still requires credentials |

Start with `cargo test --locked --workspace --all-features` and `cargo test --locked --manifest-path operator/Cargo.toml`. The [Operator guide](operator.md) explains additional validation with kubeconform. The [API test guide](testes-api.md) describes the external services. Rustfmt, Clippy with warnings treated as errors, Rustdoc, and generated projects with three resources for each driver also passed. Validation did not include deploying to Kubernetes, running the service mesh in a cluster, or building a Docker image.

## v0.9.0 results

**290 distinct Rust tests passed** on Linux with Rust 1.98. Of the 310 workspace tests, 249 ran in the local suite with all features enabled and 41 ran in external integration tests. The remaining 20 require Oracle Client and an Oracle test instance. Repeating tests under different configurations did not increase the totals.

| Test run | Passed | Coverage |
| --- | ---: | --- |
| Local workspace | 249 | GraphQL, flags, resilience, SQL validation, dashboard, and project generation |
| PostgreSQL 17.12 with TLS | 28 | Distributed leases, rejection of late writes, version conflicts, projections, replay, and atomic Outbox integration |
| Redis | 8 | Replica presence, weighted averages, application isolation, and expiration |
| RabbitMQ | 2 | Jobs, persistent publishing, groups, redelivery, and failure handling |
| Kafka | 1 | Groups, persistence, resuming delivery, and failure isolation |
| OIDC discovery | 1 | Google, GitLab.com, and the gov.br staging and production environments |
| Compose | 1 | Validation of generated configurations for both databases |

## API contracts and operations

The [API test suite](testes-api.md) performed **199 HTTP checks** with local instances of PostgreSQL, Keycloak 26.4.2, Redis, and RabbitMQ. These covered CRUD (48), Admin and telemetry (14), gateway (18), isolation and quotas (37), GraphQL (13), and integrated operations (69). WebSocket and SSE delivered 12 notifications. Two replicas delivered all ten expected notifications over Redis Pub/Sub.

- A GraphQL query requesting one authorized field and one forbidden field returned the allowed data, `null` for the other field, and an error with code 403. Tests also covered an incorrect audience, tenant switching, pagination, aliases, limits, and rejection of automatic mutations.
- In PostgreSQL, two pools competed for the same saga. The test covered lease expiration, rejection of a late write, and recovery with compensation. The generated application test confirmed SQL journal state across separate processes.
- The CQRS projection was rebuilt from 257 events. Tests included concurrent access, a gap in the history, and rollback of a combined event and Outbox write.
- The generated application ran three Admin replicas with authenticated queries. Chromium 158 verified filters, access control, Outbox retries, and the UI at four viewport widths. The [catalog screenshot](instancias.png) comes from a separate local run with four processes.
- The Python client tested gRPC with TLS and mTLS. The Discovery and Gateway HTTPS test performed two reads with a certificate and checked seven rejection scenarios. See the [mTLS guide](mesh.md).
- Chart checks ran four strict lint profiles and validated 26 resources against Kubernetes 1.32 schemas. All four policies across the two mesh profiles passed validation against Istio 1.27.3 CRD schemas. Both `istioctl validate` and `istioctl analyze --use-kube=false` ran locally.
- Formatting, Clippy, and documentation checks passed with warnings treated as errors. The generated PostgreSQL and Oracle projects each used three resources and compiled with the examples. Both also passed `cargo check --no-default-features`.

## Performance and limitations

The in-memory benchmark completed 450,000 operations, and the loopback HTTP test measured 90,000 requests with no errors. With eight clients, median throughput reached 13,544 valid responses per second. Median p95 latency across the three runs was 0.807 ms. The [performance guide](performance.md) includes raw results, commands, and thresholds for CI.

The workload used an in-memory catalog without TLS, authentication, or a database. The generator and server shared a development machine. These results cannot predict production capacity. Validation excluded Docker daemon image builds, Kubernetes deployment, and traffic through a running Istio mesh. Migrations and distributed workflows still need testing against a live Oracle database.

## v0.8.0 results

**258 distinct Rust tests passed** on Linux with Rust 1.98. The workspace contained 276 tests, including 53 external integration tests. In addition to the 223 tests in the standard all-features run, 35 external tests passed. The remaining 18 require Oracle Client and an Oracle test database.

| Test run | Passed | Coverage |
| --- | ---: | --- |
| Workspace with all features | 223 | Gateway, gRPC, saga journal, Outbox SQL, dashboard, and project generation |
| PostgreSQL 17.12 with TLS | 23 | ORM, schemas, concurrency, Outbox rollback, and transactional deduplication |
| Redis | 7 | Cache, limits, discovery, Cron, and real-time distribution |
| RabbitMQ 4.0.5 | 2 | Jobs and persistent event bus, including a repeat run over TLS |
| Kafka 4.3.2 | 1 | Persistence, redelivery, groups, and failure isolation |
| OIDC discovery | 1 | Metadata and keys for Google, GitLab.com, and the gov.br staging and production environments |
| Docker Compose | 1 | PostgreSQL and Oracle variant configurations with event and job profiles |

### Additional tests

- The generated API passed **169 HTTP checks** with Keycloak 26.4.2, PostgreSQL, Redis, and RabbitMQ. They covered CRUD (48), Admin and telemetry (14), gateway (15), isolation and limits (37), and Outbox and Operations (55). WebSocket and SSE delivered 12 notifications. Two replicas using Redis Pub/Sub delivered all ten expected notifications. See the [test guide](testes-api.md).
- Forcing an event write to fail rolled back the product write. With the broker unavailable, the pending event survived an API restart and retained its ID when published. The retry test simulated a permanent failure and checked roles, confirmation, and ID preservation.
- Kafka and RabbitMQ recovered events with their original IDs after the brokers restarted with their respective data. The PostgreSQL Outbox example produced two business effects from three deliveries, including one duplicate. The saga example resumed processing in another process after forced termination.
- The [Python client](../tests/grpc_tls.py) verified the Rust service over gRPC with TLS. The [Arara Admin](admin.md) test in Chromium 158 covered 18 gRPC calls, filters, permissions, and retries in a test application. It checked the UI at widths of 390, 760, 1,024, and 1,420 pixels.
- The [deployment test](../deploy/check.sh) validated 19 resources against Kubernetes 1.32 schemas, compared manifests with the chart, ran four strict Helm lint profiles, and confirmed rejection of 13 invalid configurations.
- Formatting, Clippy, and documentation checks passed with warnings treated as errors. Both generated projects with three CRUD resources compiled with the platform and examples. The variants without the platform passed `cargo check`. The source files in the Dockerfile build context also compiled locally.

### Limitations

Tests used local processes. The environment had no Docker daemon, Kubernetes cluster, or live Oracle database. Images, cluster installation, and Oracle migrations still need validation in those environments. Saga support in this release used SQLite with a separate journal per instance. The recovery tests did not simulate volume loss.

## v0.7.0 results

**226 distinct Rust tests passed** on Linux with Rust 1.98. The workspace contained 244 tests including external integrations. The first run executed 196. Of the 48 external checks, 30 ran separately. The remaining 18 require Oracle Client and an Oracle test instance.

| Test run | Passed | Coverage |
| --- | ---: | --- |
| Workspace with all features | 196 | Macros, Admin, Cron, discovery, circuit breakers, publishing, metrics, and context propagation between two servers |
| PostgreSQL 17.12 with TLS 1.3 | 20 | ORM operations, migrations, schemas, transactions, and account linking |
| Redis 7.4.8 | 7 | Cache, distributed rate limiting, registration, expiration, Cron coordination, cross-replica events, and reconnection |
| RabbitMQ 4.0.5 | 1 | Acknowledgments, retries, and redelivery. The repeat run over TLS counted once |
| OIDC discovery | 1 | Metadata and keys for Google, GitLab.com, and two gov.br environments. The gov.br production query passed after increasing the timeout |
| Docker Compose | 1 | Validation of generated project configurations for both databases with the jobs profile |

The code passed `cargo fmt --all --check`, Clippy with `-D warnings`, documentation checks with warnings treated as errors, and builds with individual features enabled. The CLI generated three resources for each PostgreSQL and Oracle project. Both projects passed example checks and built the API and worker. The [API test guide](testes-api.md) reproduces this workflow.

### Server integrations

- PostgreSQL, Redis, and Keycloak 26.4.2 ran as local processes. There were 48 CRUD checks, 37 isolation and quota checks, and 14 dashboard, authorization, and metrics checks. Startup rejected attempts to enable the dashboard without authentication. The reader role could not change the schedule.
- WebSocket and SSE delivered 12 notifications in the ticket test. In the Redis Pub/Sub test, two replicas, two tenants, and four SSE subscriptions produced the ten expected deliveries. No events were duplicated or sent to the wrong tenant.
- Prometheus 3.13.7 scraped the protected endpoint. OpenTelemetry Collector 0.145.0 received 619 spans for 619 requests. Grafana OSS 12.4.17 displayed data in all eight panels. Both `promtool` checks and validation of `telemetry/compose.yaml` passed.
- Chromium 158 opened [Arara Admin](admin.md) at five widths ranging from 390 to 1,400 pixels. The test exercised invalid and valid sign-ins, all five sections, pausing and resuming Cron, and sign-out without contacting external origins.

Validation of Prometheus, the Collector, and Grafana used project files with paths, addresses, and test ports adjusted for local processes. The environment had no Docker daemon. Tests excluded building and running images, accessing live Oracle, Redis over TLS, and Windows. The demo Collector does not persist traces.

## v0.6.0 results

**186 distinct Rust tests passed** on Linux with Rust 1.98. Each test counted once even when repeated with another configuration. The 18 live Oracle integrations still require Oracle Client and a test instance.

| Test run | Passed | Coverage |
| --- | ---: | --- |
| Workspace with all features | 161 | Framework, ORM, generators, development supervisor, dependency injection, scope isolation, WebSocket and SSE connections |
| PostgreSQL 17.12 with TLS 1.3 | 20 | Included migration of independent schemas using the same model |
| Redis 7.4.8 | 2 | Cache and 64 concurrent requests from two clients sharing a quota of eight |
| RabbitMQ 4.0.5 | 1 | ACK, publisher confirms, retries, failures, and redelivery. Repeated over TLS |
| OIDC discovery | 1 | Metadata for Google, GitLab.com, and both gov.br environments |
| Docker Compose 5.8.1 | 1 | PostgreSQL and Oracle project configurations, including the jobs profile |

### Generated applications and additional tests

Local CLI installation and generation of three resources ran for both drivers. Both projects passed formatting and Clippy checks and built the API and jobs example. The controller example returned both expected name values. The supervisor detected a compilation error, kept the previous version running, and applied the fix on the next build. The supervisor shutdown test ran on Linux.

The [integration suite](testes-api.md) used disposable PostgreSQL, Redis, and Keycloak 26.4.2 instances. The application passed all 48 v0.5 contract checks and 37 additional checks with two replicas. The same user queried products with identical IDs in separate schemas. Updating the first preserved the second's cache. Both replicas shared the quota. When rate limiting was mandatory and Redis was unavailable, the API returned 503.

Two WebSocket connections and two SSE connections each received three write events for the authorized tenant. The test also verified rejection of another origin, ticket expiration, prevention of ticket reuse, and absence of events from the other tenant. In Chromium, the real-time demo updated the counter and responded to the echo request. Swagger UI loaded only local assets and returned 200 for the Bearer-authenticated query. The generated API specification passed OpenAPI 3.0 schema validation.

The environment had no Docker daemon. Compose validation excluded image builds, running images, and the shared PostgreSQL Unix socket. The initialization script and application account access were tested over local TCP. The tests did not cover live Oracle, Redis over TLS, or Windows. In v0.6 the [event hub](realtime.md) worked only within the local process.

To reproduce these results, see the commands for [Compose](docker.md), [RabbitMQ](jobs.md), [distributed rate limiting](rate-limit.md), [Redis](redis.md), and the [generated API](testes-api.md), along with the local and integration test sections at the end of this page.

## v0.5.0 results

| Test run | Result |
| --- | --- |
| Workspace with all features | 135 local tests passed |
| PostgreSQL 17.12 with TLS 1.3 | 19 tests passed |
| Redis 7.4.8 | 1 integration test passed, covering expiration and concurrent invalidation |
| OIDC discovery | 1 test passed for Google, GitLab.com, and the gov.br staging and production environments |
| [Generated application](testes-api.md) | 48 HTTP requests verified with local PostgreSQL, Redis, and Keycloak 26.4.2 |
| Swagger UI | Contract validated against the OpenAPI 3.0 schema. Chromium loaded local assets and received 200 for an authenticated GET on products |
| Oracle | The generated executable and driver compiled. All 18 live database tests remain pending |

The **156 Rust tests** comprised 135 local tests, 19 PostgreSQL tests, one Redis test, and one OIDC discovery test. Application requests and the browser test were additional checks. The local suite also ran with the framework's default features disabled and with the ORM configured for Oracle alone. Generated projects for both databases passed formatting, Clippy, and build checks. The live Redis test used TCP over loopback. TLS with `rediss://` still needs validation.

To repeat the tests, follow the [API test guide](testes-api.md), the [Redis test guide](redis.md), and the commands at the end of this file.

## v0.4.0 results

| Test run | Result |
| --- | --- |
| Full workspace with all features | 108 local tests passed |
| PostgreSQL 17.12 with TLS 1.3 | 19 integration tests passed |
| OIDC discovery with configured timeouts | 1 external test passed |
| Live Oracle | 18 tests pending |

The **128 passing tests** include the 97 tests from the standalone package. Formatting, Clippy, and documentation checks also ran. The previous release's HTTP contract still tests integration between routes, the ORM, and a live database.

The first issuer discovery attempt timed out while connecting to GitLab.com with the default settings. The new timeout setting allowed discovery to complete with 15 seconds for connection and 30 seconds per request, preserving the defaults of 4 and 8 seconds. The test checked public metadata and keys for Google, GitLab.com, and the gov.br staging and production environments. It did not sign in to or link real accounts.

## v0.4 coverage

| Feature | Validation |
| --- | --- |
| [JOINs](../crates/arara-orm/tests/joins.rs) | LEFT JOIN preserved a source row without an active target. The IN subquery preserved parameter order |
| [Savepoints](../crates/arara-orm/tests/savepoints.rs) | Recovery from a uniqueness violation, hook veto during a batch, innermost rollback, cancellation, and root transaction rollback |
| [Cascades](../crates/arara-orm/tests/cascade.rs) | Five tables with foreign keys and uniqueness constraints. Checks covered the generated ID, child ownership, preservation of omitted items, and rollback on failure |
| [UUID and JSON](../crates/arara-orm/tests/types.rs) | UUID relationships and queries, JSONB, the distinction between SQL NULL and JSON null, and round trips for batch values |
| [Schemas and pagination](../crates/arara-orm/tests/schema_page.rs) | Two schemas with identical keys and different content. Preloading, JOINs, pagination, soft deletes, savepoints, and rejection of cross-schema subqueries |
| [Generator](gerador.md) | Reading a live database catalog, mapping the `type` column, and compiling the generated code as a standalone library and through Arara Web |
| [Telemetry](telemetria.md) | Two events for two reads, inside and outside a transaction. Checks verified counters and the absence of SQL and parameters. An external consumer also exported the duration histogram and row counter |

The existing suite still covers the original CRUD contract, versioned migrations, AutoMigrate, soft deletes, hooks, batch writes, and nested preloads. The catalog example passed twice. A verification query confirmed that all three tables were empty at the end.

An external consumer compiled examples from the schema, cascade, JOIN, type, and savepoint guides. The schema example queried an open order and verified that approval reduced the open count from one to zero.

## Limitations

The Oracle driver compiled with only the Oracle feature enabled and with PostgreSQL enabled as well. Local tests covered SQL generation, simulated metadata, type conversion, and executor behavior. The environment lacked Oracle Client and a test instance, so Oracle DDL and DML execution still require [validation](oracle-orm.md). For the Oracle schema test, configure a test user with a simple SQL identifier and permission to create objects in its own schema. The test involving two distinct schemas ran only on PostgreSQL.

Telemetry is optional. These results describe functional coverage. See the performance section for benchmarks. The PostgreSQL test requires a disposable database with permission to create schemas, DDL privileges on the `public` schema, and `public` as the default schema.

## Repeat local checks

From the distribution root, use stable Rust with Cargo, rustfmt, and Clippy. Validation ran on Linux with Rust 1.98.0.

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-features --all-targets -- -D warnings
cargo test --locked --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --all-features --no-deps
```

## Repeat integration tests

Configure the [database environment variables](bancos.md). Write tests create and drop tables. Use only a disposable instance with a dedicated schema, DDL privileges, and, for Oracle, a tablespace quota. A failure may leave objects that require cleanup. Choose the command for your database.

For the full suite, first apply the [identity schema](identidades-sql.md) from `sql/postgres.sql` or `sql/oracle.sql`. Identity tests insert fictional data and leave it in place.

```sh
ARARA_ORM_TEST=1 ARARA_TEST_ACCOUNTS=1 cargo test --locked --workspace --all-features -- --ignored postgres
ARARA_ORM_TEST=1 ARARA_TEST_ACCOUNTS=1 cargo test --locked --workspace --all-features -- --ignored oracle
```

To run only the ORM tests, replace `--workspace` with `-p arara-orm`. This subset does not require the identity schema. OIDC discovery requires internet access and runs independently of the databases.

```sh
ARARA_OIDC_CONNECT_MS=15000 ARARA_OIDC_REQUEST_MS=30000 cargo test --locked -p arara --all-features --lib discovery_live -- --ignored --nocapture
```
