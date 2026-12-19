# Benchmarks and HTTP load testing

**English** · [Português (Brasil)](pt-BR/performance.md) · [All guides](README.md)

In the local v0.9 test, **8 clients sustained 13,544 valid responses per second** with a p95 latency of 0.807 ms. At 32 clients, median throughput fell to 12,985 requests/s and p95 rose to 3.071 ms. Under these conditions, increasing concurrency to 32 added latency without improving throughput. The Python load generator shares the server's machine and may also limit throughput.

## Local load test

The [load generator](../perf/load.py) starts the [server](../examples/load_target.rs) on an available port at `127.0.0.1` and shuts it down when the test finishes. The interface does not accept target URLs, and the client does not follow redirects. The [test routes](../perf/routes.rs) use Arara filters, an in-memory catalog, and dependency injection. For every four requests, the client fetches text once with `GET /ping`, performs two lookups with a route parameter using `GET /produtos/42`, and requests a quote with a JSON payload using `POST /cotacao`.

Run the following commands from the Arara repository root on Linux with Cargo and Python 3.12. You can reuse an existing Python environment with `aiohttp` installed.

```sh
venv=$(mktemp -d)
python3 -m venv "$venv"
. "$venv/bin/activate"
python3 -m pip install aiohttp==3.14.5
cargo build --release --locked --no-default-features --example load_target
python3 tests/load_test.py
python3 perf/load.py --clients 1 8 32 --requests 10000 --warmup 1000 --rounds 3 > carga.json
```

If you use a custom Cargo build directory, export `CARGO_TARGET_DIR` so the generator can find the binary. The [load generator tests](../tests/load_test.py) check percentiles, exclusion of failed requests from throughput, load limits, the response contract, the 422 response for an invalid DTO, and the exit status when a target is missed.

### HTTP/1.1 results

The test sent 90,000 measured requests and 3,000 warm-up requests. Each concurrency level used a fresh session with persistent connections and excluded the first 1,000 requests from the statistics. The throughput and percentile columns show the median of each metric across three runs of 10,000 requests. The range gives the lowest and highest observed throughput. See the [per-run measurements](../perf/reference-http.json).

| Clients | Valid requests/s | Range (requests/s) | p50 (ms) | p95 (ms) | p99 (ms) | Errors |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 8,255 | 6,803–10,827 | 0.102 | 0.193 | 0.332 | 0 |
| 8 | 13,544 | 12,520–15,832 | 0.567 | 0.807 | 1.433 | 0 |
| 32 | 12,985 | 11,946–15,446 | 2.369 | 3.071 | 3.874 | 0 |

The generator uses a closed-loop workload. Each client waits for a response before starting the next request. Latency runs from sending the request through reading the entire response body and includes scheduling delays in the generator. Percentiles use rank `ceil(p × n / 100)` in the sorted samples, including failures. Throughput is the number of valid responses divided by total run time. A valid response requires status 200, a 32-character hexadecimal request ID, and an exact body match. The report distinguishes transport errors, timeouts, and status, header, and content mismatches.

### Automated checks

The process exits with a nonzero status if a request fails or a run misses any supplied threshold. This quick check uses illustrative targets. Calibrate them on a stable runner.

```sh
python3 perf/load.py --clients 8 --requests 5000 --warmup 500 --rounds 2 \
  --max-p95-ms 10 --min-rps 1000
```

The script limits the workload to 64 clients per level, eight levels, and 500,000 measured requests in total. Each request has a 2-second timeout. The entire script has a 120-second timeout. The server requests shutdown after 150 seconds in case the generator stops unexpectedly.

## In-memory router benchmark

The [Rust benchmark](../benches/http.rs) runs the same routes through `Router::oneshot`, one request at a time on a single Tokio thread. Each sample includes request construction, router cloning, filters, the handler, and reading the response body, without using sockets. Run time also includes correctness checks. The benchmark stops if it encounters an unexpected status, header, or body.

```sh
for rodada in 1 2 3; do
    ARARA_BENCH_SAMPLES=50000 cargo bench --locked --no-default-features --bench http
done > roteador.jsonl
```

Each run collects 50,000 timed samples per route after 2,000 warm-up samples per route. The table shows the median of each metric across [three runs](../perf/reference-router.jsonl) totaling 450,000 valid samples. The raw files record latencies in nanoseconds.

| Operation | Ops/s | p50 (µs) | p95 (µs) | p99 (µs) |
| --- | ---: | ---: | ---: | ---: |
| `GET /ping` | 210,875 | 3.866 | 4.697 | 5.619 |
| `GET /produtos/42` | 233,220 | 4.227 | 4.937 | 5.939 |
| `POST /cotacao` | 183,553 | 4.967 | 5.569 | 6.650 |

## Environment and limitations

The measurements used a shared Linux 6.18.64 virtual machine with an AMD EPYC 9V45 CPU, nine visible logical processors, Rust 1.98.0, Python 3.12.16, and aiohttp 3.14.5. The HTTP server uses two Tokio worker threads. Both binaries used optimized builds with optional features disabled.

Run-to-run variation makes small differences in route rankings unreliable. Use these results to guide local investigations. For capacity planning, repeat the test with your actual business workflow and a separate load generator. This series excludes databases, Keycloak, gateways, TLS, calls to other services, and event persistence.
