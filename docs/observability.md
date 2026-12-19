# HTTP observability

**English** · [Português (Brasil)](pt-BR/observability.md) · [All guides](README.md)

Enable the `observability` feature. Each `Observability` instance maintains its own counters. Clones share state across the server, Arara Admin, and the shutdown routine. The application can collect local metrics without starting any external services.

```rust
use arara::{App, observability::Observability};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let obs = Observability::from_env("pedidos")?;
    let app = obs.instrument(App::new().get("/pedidos/:id", || async { "ok" }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    let result = arara::axum::serve(listener, app.into_router())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await;
    obs.shutdown().await?;
    Ok(result?)
}
```

The service name accepts up to 128 ASCII letters, digits, periods, hyphens, and underscores. Use `Observability::new(servico, token, endpoint)` to supply options directly. Pass `None` for any output you want to disable.

| Variable | When set | When unset |
| --- | --- | --- |
| `ARARA_METRICS_TOKEN` | Reserves `GET /metrics` with Bearer authentication. Use 24 to 256 characters drawn from ASCII letters, digits, `-`, and `_`. | The library skips route registration. |
| `ARARA_OTLP_ENDPOINT` | Full OTLP/HTTP Protobuf trace URL, including `/v1/traces`. Accepts HTTPS or loopback HTTP, without credentials, a query string, or a fragment. | The exporter remains disabled. |
| `ARARA_GRAFANA_PASSWORD` | Initial `admin` password for the Compose deployment, used when the volume is first created. | Compose requires this variable to start. |

The metrics endpoint uses a dedicated credential and bypasses application filters. Do not register another route at the same path. A missing or incorrect token returns `401`. Keep the route on a management network and use TLS when sending the token beyond the development machine.

## Run the example

From the repository root, use Bash in an isolated development environment with a version of Docker Compose that supports secrets from environment variables. The example opens port 3000 on local interfaces so the Prometheus container can reach `host.docker.internal:3000`. Restrict the port to the Docker network or set `ARARA_BIND` to a bridge address accessible from the container.

```sh
export ARARA_METRICS_TOKEN="$(openssl rand -hex 32)"
read -rsp 'Choose a Grafana admin password ' ARARA_GRAFANA_PASSWORD
echo
export ARARA_GRAFANA_PASSWORD
export ARARA_OTLP_ENDPOINT=http://127.0.0.1:4318/v1/traces
docker compose -f telemetry/compose.yaml up -d
ARARA_BIND=0.0.0.0:3000 cargo run --no-default-features --features observability --example observability
```

In another terminal, generate traffic for several five-second scrape intervals.

```sh
for i in $(seq 1 30); do
  curl -s -o /dev/null "http://127.0.0.1:3000/hello/$i"
  curl -s -o /dev/null http://127.0.0.1:3000/failure
  sleep 1
done
docker compose -f telemetry/compose.yaml logs collector
```

Check the `arara` target on the [Prometheus targets page](http://127.0.0.1:9090/targets). Sign in to the [Arara · HTTP dashboard](http://127.0.0.1:3001/d/arara-http) with `admin` and the password you chose in the first terminal. The dashboard shows traffic, error ratio, p95 latency, in-flight requests, per-route time series, and scrape health. Rates require at least two scrapes of the same series. An interval with no requests has no p95 or error ratio.

The Collector logs incoming batches. To retain and query traces in production, configure an exporter for your backend in `telemetry/otel-collector.yaml`. The provisioned Grafana dashboard queries Prometheus. Stop the application with Ctrl+C and run `docker compose -f telemetry/compose.yaml down` in the first terminal. The Grafana and Prometheus volumes persist.

![Eight Grafana panels showing local test data from the example](grafana.png)

## Metrics and limits

| Prometheus series | Measurement |
| --- | --- |
| `arara_http_requests_total` | Responses produced, including 4xx and 5xx. |
| `arara_http_errors_total` | Responses with a 5xx status code. |
| `arara_http_request_duration_seconds` | Histogram of time until response headers are ready, including timeouts. For streams, measurement ends before the last byte is sent. |
| `arara_http_in_flight` | Requests still awaiting a response. Cancellation decrements the counter. |

The `service` label identifies the application. Counters and histograms also use `method` and `route`. The library uses registered patterns such as `/hello/{name}` and groups unknown paths under `<fallback>`. Unknown methods become `_OTHER`. Patterns longer than 256 bytes become `<long>`. After 255 combinations, new ones go into `<overflow>`. The collector skips `/metrics`, `/admin`, and `/admin/*` to exclude periodic polling. Labels and span attributes omit raw URIs, query strings, bodies, credentials, and tenant identities.

`obs.snapshot()` returns local totals since startup, mean latency in milliseconds, per-route statistics, and `history`. The history holds up to 60 per-second response counts in chronological order. The last second is still in progress. Data resets when the process restarts. Use Prometheus to aggregate across replicas.

## Distributed context

The exporter creates a server span for each sampled request and uses W3C `traceparent`. The context follows the handler's future across suspension points. With both `discovery` and `observability` enabled, `Discovery::get` propagates context automatically. For a custom client, create a fresh header map in the handler.

```rust
let mut headers = arara::axum::http::HeaderMap::new();
arara::observability::inject_context(&mut headers);
let response = client.get(url).headers(headers).send().await?;
```

Arara discards incoming `tracestate` and `baggage`. The SDK provider belongs to the application and leaves the global process provider unchanged. The bounded batch export queue can drop spans under heavy load. The HTTP client enforces a 3-second timeout per export and refuses redirects. Call `shutdown().await` once after draining requests. Shutdown waits up to 5 seconds.

## Run the tests

```sh
cargo test -p arara --no-default-features --features observability --lib observability
cargo test -p arara --no-default-features --features observability --test observability
```

The integration test starts a loopback HTTP receiver and verifies the export method, Protobuf payload, remote trace IDs, and absence of sensitive data.
