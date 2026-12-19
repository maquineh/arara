# Load testing the generated API

**English** · [Português (Brasil)](pt-BR/carga-integrada.md) · [All guides](README.md)

The [load generator](../perf/stack.py) exercises a `release` build of `loja` with PostgreSQL over TLS, Keycloak, Redis caching, and HTTP and SQL auditing. Use the [router benchmark](performance.md) to measure the cost of in-memory routes.

## Local results for v1.0.0

All **18,432 measured requests passed**. With 16 clients, median throughput reached 7,484.52 valid responses per second. Across the three runs at that concurrency, p95 product lookup latency was 1.465 ms for a `HIT` and 3.613 ms for a `MISS`.

The table shows the median of each metric across three runs. The [results by run and operation](../perf/stack-reference.json) report times in nanoseconds.

| Clients | Valid responses/s | p50 (ms) | p95 (ms) | p99 (ms) | Failures |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1,224.22 | 0.550 | 1.465 | 3.812 | 0 |
| 8 | 5,805.38 | 1.071 | 2.048 | 3.153 | 0 |
| 16 | 7,484.52 | 1.583 | 2.828 | 3.334 | 0 |

The audit log recorded 19,218 requests, including 768 warm-up requests, one OpenAPI request, one unauthenticated attempt, and 16 product creations. All 4,816 writes, including the initial inserts and warm-up updates, matched the SQL audit trail. All 16 final records matched the expected values.

This short test ran on Linux with Rust 1.98.0, Python 3.12.16, aiohttp 3.14.5, Keycloak 26.4.2, Redis 7.4.8, and PostgreSQL 17.12 over TLS 1.3. The client, API, and services shared a machine. With 16 clients, throughput ranged from 6,562.47 to 7,903.24 responses/s. These results describe a synchronized local workload. For production capacity planning, run longer tests with realistic network conditions, write ratios, and concurrency.

## Reproduce the test

Use Linux with Rust, Python 3.12, `psql`, Java 21, and a freshly unpacked Keycloak distribution as described in the [API test guide](testes-api.md). Set up disposable instances of PostgreSQL with TLS and Redis. Run the commands from the Arara repository root.

| Variable | Expected value |
| --- | --- |
| `KEYCLOAK_HOME` | Path to a distribution without a local database or external integrations |
| `ARARA_POSTGRES_URL` | `postgresql://usuario:senha@127.0.0.1:5432/arara_test?sslmode=require` with test credentials supplied through the environment and permission to create schemas |
| `ARARA_POSTGRES_CA` | Path to a trusted PEM certificate for the server at `127.0.0.1` |
| `ARARA_REDIS_URL` | `redis://127.0.0.1:6379` with the port of the test Redis instance |
| `ARARA_STACK_REPORT` | Optional. A new report file, defaulting to `stack-results.json` |

The [runner](../tests/stack_load.py) restricts destinations to `127.0.0.1` with an explicit port. The API listens on a random port. The HTTP client ignores proxy environment variables and does not follow redirects. Use a dedicated test database user. Percent-encode any reserved characters in the URL credentials.

```sh
set -eu
work=$(mktemp -d)
python3 -m venv "$work/venv"
. "$work/venv/bin/activate"
python3 -m pip install aiohttp==3.14.5
python3 tests/stack_test.py
cargo install --locked --path crates/arara-cli --root "$work/tools"
export PATH="$work/tools/bin:$PATH"
arara new "$work/loja" --db postgres --arara-path "$PWD"
(
  cd "$work/loja"
  arara generate crud produto nome:string:min=2:max=120 preco:i64:min=0 ativo:bool
  arara generate crud cliente nome:string email:email
  arara generate crud categoria nome:string:max=80
  cargo generate-lockfile
  cargo build --release --locked --target-dir "$work/target" -j2
)
ARARA_CLI_E2E=1 ARARA_STACK_LOAD=1 python3 tests/keycloak_e2e.py "$work/target/release/loja"
```

With `ARARA_STACK_LOAD=1`, the [Keycloak script](../tests/keycloak_e2e.py) runs only the integrated load test. It creates a temporary realm and issues reader and writer tokens before measurement starts. Each authenticated request goes through token validation and authorization for the `acme` tenant. Throughput excludes token issuance.

The runner creates a randomly named schema, applies migrations, and starts the server with GraphQL and auditing enabled. Cache keys use a unique prefix and expire automatically. On shutdown, the runner drops the test schema and discards the audit key and temporary HTTP log. Forced termination may prevent cleanup. Discard the test services after the run.

## What the test measures

Setup checks that OpenAPI lists all three resources, requires HTTP 401 for a request without a token, and creates 16 products. Each client gets its own product and changes its price on every cycle. Clients write in parallel, then wait for all writes to finish before reading. A new product cache generation invalidates entries for other IDs too. If the generation changes during a lookup, the service may return `BYPASS`. Synchronizing the clients lets the test check for specific `MISS` and `HIT` responses.

| Step | Expected result |
| --- | --- |
| `PUT /produtos/{id}` | The writer receives the product fields and the new price |
| `GET /produtos/{id}` | The reader receives the same fields with `X-Arara-Cache: MISS` |
| `POST /graphql` | `produtosById` returns the updated record with ID and price as strings, no errors, and `Cache-Control: no-store` |
| `GET /produtos/{id}` | The reader receives the same fields with `X-Arara-Cache: HIT` |

Each concurrency level (1, 8, and 16 clients) starts with 256 warm-up requests. Three runs of 2,048 requests at each level yield **18,432 measured requests**. Throughput is the number of valid responses divided by the run duration, including waits between steps. Latency runs from sending the request through reading the response body. Percentiles use the nearest-rank method and include failed attempts. The distributions in `by_operation` pool all three runs at each level.

Transport errors, 3-second timeouts, unexpected status codes, invalid JSON, incorrect data, and unexpected cache states all fail the test. Each run must keep p95 at or below 2 seconds. This generous limit catches severe regressions. The process exits with a nonzero status on failure. Setup or warm-up failures stop the test before it generates a report.

After the test, the runner uses `psql` with TLS `verify-full` to compare the final data against expected values. It also checks that HTTP request IDs are unique, that the unauthorized request was denied, and that each write's request ID, method, and actor match the transactional audit trail. The report includes only aggregate counts from these checks.
