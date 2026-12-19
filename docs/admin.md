# Arara Admin

**English** · [Português (Brasil)](pt-BR/admin.md) · [All guides](README.md)

Arara Admin is a dashboard served by the Rust application. It displays application replicas, counters for the current instance, the service catalog, circuit breakers, Cron jobs, and Redis event bus status. The responsive UI uses local HTML, CSS, JavaScript, and SVG assets. It runs without Node.js, Grafana, or external font services.

![Overview showing data from a local catalog run](admin.png)

## Test the catalog on loopback

From the framework root, generate a temporary key for the [example](../examples/admin.rs). Display the key only in your local terminal.

```sh
export ARARA_ADMIN_TOKEN="$(openssl rand -hex 32)"
printf '%s\n' "$ARARA_ADMIN_TOKEN"
cargo run --locked --no-default-features --features admin --example admin
```

Open the [local dashboard](http://127.0.0.1:3107/admin) and paste the value without the `Bearer` prefix. Send a few requests from another terminal.

```sh
curl -i http://127.0.0.1:3107/api/produtos \
  -H 'Content-Type: application/json' \
  -d '{"nome":"Café","centavos":1600}'
curl http://127.0.0.1:3107/api/produtos/1
curl http://127.0.0.1:3107/api/produtos
```

The example catalog holds up to 1,000 records in memory. Its product routes allow unauthenticated access. The dashboard requires the key. Every 10 seconds, the `verificar-catalogo` job checks `/health` using service discovery and a circuit breaker. Under **Agendamentos** (Schedules), pause the job, watch the count, and resume it. After signing out, stop the example with Ctrl+C and run `unset ARARA_ADMIN_TOKEN`.

To include the event bus in the demo, export `ARARA_EVENT_BUS_URL` and `ARARA_EVENT_BUS_PREFIX` before startup. Creating a product also publishes its ID. A second job publishes a status update every 15 seconds. The screenshot above includes the `macros` and `realtime` examples running on other ports, listed alongside the catalog in `ARARA_SERVICES`. The chart shows actual test traffic.

## Enable Admin in a generated API

Configure the application's [Keycloak client](keycloak.md) and token audience. Use **client roles** for `ARARA_KEYCLOAK_CLIENT_ID`. Realm roles and CRUD resource permissions do not grant dashboard access. After creating an API with `arara new` and applying migrations, start the server with the following commands.

```sh
export ARARA_ADMIN=1
export ARARA_DB_CHECK_CRON='*/5 * * * *'
cargo run -- serve
```

Open the [API dashboard](http://127.0.0.1:3000/admin) with an access token issued for the API. The optional job opens and rolls back an empty transaction every five minutes on a UTC schedule. Your application can register additional jobs with `Application::schedule`. The `plan` and `migrate` commands leave the scheduler stopped.

| Permission | Allowed operation |
| --- | --- |
| No token | Load the empty HTML shell and static assets |
| `arara:admin:read` | Read `GET /admin/api/overview` |
| `arara:admin:write` | Read the overview and call `POST /admin/api/cron/{name}/pause` or `POST /admin/api/cron/{name}/resume` |

The dashboard is disabled by default. Setting both `ARARA_ADMIN=1` and `ARARA_DEV_NO_AUTH=1` prevents startup. The generated API does not accept `ARARA_ADMIN_TOKEN`. Custom applications can explicitly use `Admin::with_token`, which grants write access. Use separate credentials for the dashboard and [Prometheus](observability.md). Restrict administrative access at the network level and use HTTPS outside loopback development.

The browser keeps the token in page memory and sends it in the authorization header. Signing out clears the local session. Invalid or expired tokens return 401. Insufficient permissions return 403. The dashboard polls the server every five seconds while the tab is visible. The pause button at the top stops only data refreshes.

## Application instances

![Catalog with four local instances](instancias.png)

The [mobile view](instancias-mobile.png) offers the same filters.

The `/admin#instancias` tab compares replicas publishing to the same Redis instance with the same application name and prefix. Use a separate prefix for each environment. Enable the following settings on each API replica after configuring Keycloak. Replace `loja-01` with a unique operational name or omit the variable to generate a random ID.

```sh
export ARARA_ADMIN=1
export ARARA_ADMIN_CLUSTER=1
export ARARA_REDIS_URL=redis://127.0.0.1:6379/0
export ARARA_ADMIN_CLUSTER_PREFIX=loja-homologacao
export ARARA_INSTANCE_ID=loja-01
cargo run -- serve
```

The `cluster` field in `GET /admin/api/overview` contains totals, the local ID, and an `instances` collection with the samples. Both read and write roles allow this query. The tab supports searching by ID and filtering by status or by the instance that answered the most recent request. Filters affect only the table. Other tabs still identify the responding replica in their headers. The instances tab is read-only. Cron commands remain local. When using a load balancer, direct operations to the intended replica.

### Reading the indicators

- Each process publishes a sample at startup and refreshes its heartbeat every five seconds while the dashboard is mounted. Sample age uses the Redis clock. A heartbeat shows that the publisher is responding. Check `/health/ready` for API readiness.
- After 15 seconds without a heartbeat, the instance becomes `stale` and drops out of the totals. After 30 seconds, it disappears from the list. Each process gets a random internal ID so replicas with the same name cannot overwrite one another. During a restart, two processes may share a label until the old sample expires.
- The request total sums cumulative counters since startup for each active replica. Latency is a response-count-weighted mean. The error rate divides total 5xx responses by total requests. Restarts and changes in replica count can reduce these totals.
- The traffic chart sums the available complete seconds up to the oldest sample, aligning them by sample age. Collection clocks may differ by fractions of a second. The distribution compares cumulative totals across active replicas. With six or more replicas, the chart groups those with the lowest volume under **Outras** (Others).

Each group supports up to 256 processes within the retention period. The keys `PREFIXO:admin:v1:{hash-da-aplicação}:members` and `PREFIXO:admin:v1:{hash-da-aplicação}:samples` use a sorted set and a hash with expiration. The Redis account needs permission to run `EVAL` and the commands in the [presence scripts](../src/admin/cluster.rs). Restrict access to application keys and use `rediss://` outside the local environment. The default prefix is `arara`. An explicit ID must contain 1 to 128 ASCII letters, digits, periods, hyphens, or underscores. Choose names suitable for all operators to see.

Redis receives the replica ID, framework version, uptime, and aggregate HTTP metrics. Samples exclude tokens, parameters, routes, job names, and business events. If Redis fails, the response sets `cluster.unavailable` and the dashboard keeps the local view available. The publisher retries on the next cycle. In a custom application, call `Admin::cluster_from_env()?` or `Admin::cluster(url, prefix, Some(id))?` in the Tokio runtime before `router()`.

### Two-instance demo

Build the catalog from the project root. With Redis running locally, configure both terminals with the temporary key from the loopback example and the `ARARA_ADMIN_CLUSTER`, `ARARA_REDIS_URL`, and `ARARA_ADMIN_CLUSTER_PREFIX` variables above. Use a test prefix. Run one command in each terminal.

```sh
ARARA_INSTANCE_ID=catalogo-01 ARARA_ADMIN_DEMO_PORT=3107 cargo run --locked --no-default-features --features admin --example admin
ARARA_INSTANCE_ID=catalogo-02 ARARA_ADMIN_DEMO_PORT=3117 cargo run --locked --no-default-features --features admin --example admin
```

Query `/api/produtos` on both ports and open [Instâncias (Instances)](http://127.0.0.1:3107/admin#instancias). Stop the second process to watch its sample age and expire. Each process keeps its own catalog data. Run the following command to repeat the [automated test](../tests/admin_cluster.rs) with a disposable Redis instance.

```sh
ARARA_REDIS_TEST_URL=redis://127.0.0.1:6379/0 cargo test --locked --no-default-features --features admin --test admin_cluster -- --include-ignored
```

## Operations in v0.8

In the generated API, open `/admin#operacoes`. The `GET /admin/api/overview` endpoint provides the `integrations` object and the `replay` flag. Unconfigured systems appear as disabled. If a database or journal query fails, the dashboard marks the system as unavailable.

![Operations for the loja API after replaying a test event](operacoes.png)

- **API Gateway and gRPC** show routes, services, calls, and errors for the current instance. The gateway breaks out access denials.
- **Eventos persistentes** (Persistent events) shows local [Kafka or RabbitMQ client](durable.md) counters. Acknowledgments reset when the process restarts. The Outbox publication total comes from the database and may be higher.
- **Outbox transacional** (Transactional Outbox) aggregates schemas across all configured tenants. A query taking longer than three seconds may indicate unavailability even when the publisher is active.
- **Sagas recentes** (Recent sagas) lets you filter the last 20 updates by status. It shows workflow names, steps, and timestamps. The dashboard omits inputs and results. To resume a workflow, use the [orchestrator](saga.md) in the application.

### Retry permanent failures

Investigate and fix the cause of the failure before retrying. This action requires **both client roles** `arara:admin:write` and `arara:outbox:retry`. The local demo key cannot authorize retries. After confirmation, the browser sends `POST /admin/api/outbox/retry` with `X-Arara-Confirm: retry-dead` and the access token.

The action requeues permanent failures for **all configured tenants** and preserves their IDs. Each schema updates separately. Retries can produce duplicates. Check the dashboard for status and use idempotent consumers. To operate on a single tenant, see [Outbox::retry_dead](outbox.md). Messages already isolated in a consumer's dead-letter queue follow a separate recovery process.

## Interpreting the data

- **HTTP** shows volume, mean requests per second over complete intervals in the window, response time, and the proportion of 5xx errors. The latest chart point represents a partial second. The dashboard omits URL parameters and user data.
- **Serviços** (Services) lists names, distinct origin counts, and the local circuit breaker for each service. A closed circuit allows calls. It does not guarantee a healthy destination. The view distinguishes missing configuration from a registry failure.
- **Agendamentos** (Schedules) shows UTC times and job executions. Pausing a job leaves current work running. The pause affects only the process that received the request and resets on restart. In a cluster, use a per-replica administrative route or instance affinity. For automatic coordination, see [Cron with Redis](cron.md).
- **Eventos** (Events) shows publication acknowledgments, remote messages, failures, and reconnections. [Redis Pub/Sub](events.md) keeps no replay history.

Local metrics aggregate tenants on the current instance. The Instances tab sums metrics across active replicas. Grant administrative roles only to application operators. To aggregate multiple instances and retain time series, see the [provisioned Grafana dashboard](observability.md).
