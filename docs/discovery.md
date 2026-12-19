# Service discovery and circuit breakers

**English** · [Português (Brasil)](pt-BR/discovery.md) · [All guides](README.md)

The `discovery` feature provides two modules. The `arara::discovery` module combines application-defined destinations with temporary registrations in Redis. The `arara::circuit` module protects asynchronous operations, including calls made with your own client.

Since v0.9, `Discovery::from_env` also reads [resilience policies](policies.md) and [mTLS client credentials](mesh.md). When configuring discovery in Rust, call `with_resilience` and `with_mtls` before cloning the catalog or registering it with the application.

## Run the local example

The [example](../examples/discovery.rs) starts a catalog serving `GET /health` on port 3101 and a gateway on port 3100. To test without Redis, use the static configuration.

```sh
ARARA_SERVICES=catalogo=http://127.0.0.1:3101 \
  cargo run --locked --no-default-features --features discovery --example discovery
```

In another terminal, run `curl -i http://127.0.0.1:3100/check`. The gateway returns **200** when the catalog responds successfully and **503** when the request fails. Press Ctrl+C to stop.

To test dynamic registration, use a development Redis instance and run the same example with `ARARA_SERVICES` unset. The process advertises the catalog and renews its registration while it runs.

```sh
ARARA_DISCOVERY_URL=redis://127.0.0.1:6379/0 \
ARARA_DISCOVERY_PREFIX=loja:dev \
ARARA_SERVICE_NAME=catalogo \
ARARA_SERVICE_URL=http://127.0.0.1:3101 \
ARARA_SERVICE_TTL_SECONDS=15 \
  cargo run --locked --no-default-features --features discovery --example discovery
```

## Integrate with your application

In generated APIs, `serve` loads the variables below, registers discovery for dependency injection, shares the instance with Arara Admin when enabled, and cancels the registration on shutdown. To use the discovery client in a custom handler, inject `Inject<Discovery>`.

Construct one `Discovery` instance and share its clones. The call to `Discovery::from_env()?` reads the configuration. An application that advertises no service and has no discovery sources receives `None`. Consumers need only the sources. To advertise your own instance, configure its name and URL and keep the registration handle alive.

```rust
use arara::{App, discovery::Discovery};

async fn serve(app: App) -> Result<(), Box<dyn std::error::Error>> {
    let discovery = Discovery::from_env()?.ok_or("configure service discovery")?;
    let registration = discovery.start_registration_from_env().await?;
    let result = app.service(discovery).run("127.0.0.1:3000").await;
    if let Some(registration) = registration {
        registration.shutdown().await?;
    }
    result?;
    Ok(())
}
```

In handlers, extract `d: Inject<Discovery>`. The call `d.get("catalogo", "/health").await` selects the next origin and applies the circuit breaker. Use `lookup("catalogo")` to list unique origins in a stable order. Use `resolve("catalogo")` to advance the rotation without an HTTP request. Within a process, clones share each service's rotation and circuit breaker state. The [example](../examples/discovery.rs) shows how to wait for Ctrl+C before unregistering.

| Variable | Usage |
| --- | --- |
| `ARARA_SERVICES` | Comma-separated pairs. Repeat a name to distribute calls, as in `catalogo=https://a.example,catalogo=https://b.example`. |
| `ARARA_DISCOVERY_URL` | Dedicated Redis connection for discovery. Required to advertise services. |
| `ARARA_DISCOVERY_PREFIX` | Defaults to `arara`. Replicas in the same environment must use the same prefix and logical database. |
| `ARARA_SERVICE_NAME` | Up to 63 ASCII characters. Start with a letter or digit. Subsequent characters may also include periods, hyphens, and underscores. |
| `ARARA_SERVICE_URL` | HTTPS origin without credentials, path, query, or fragment. HTTP is allowed on loopback and localhost for development. |
| `ARARA_SERVICE_TTL_SECONDS` | Registration lifetime from 1 to 3,600 seconds. Defaults to 30 seconds. |

For manual control, call `d.register(nome, origem, 30).await?`, then `lease.renew().await?` and `lease.remove().await?`. Manually renewing an expired lease returns `Error::Expired`.

For automatic renewal, call `lease.heartbeat()`. The worker attempts renewal every third of the TTL and registers again if the lease is lost. Dropping the handle stops renewal. After an abrupt exit, the registration stays visible until it expires. A static origin remains available even when a dynamic registration for the same origin expires.

## Failures and recovery

The default circuit breaker opens after three consecutive failures. It rejects calls for 15 seconds, then allows a single probe. A successful probe closes the circuit. A failed, timed-out, or canceled probe restarts the waiting period. Late responses from calls made before the circuit opened cannot change its current state.

The dashboard can call `d.snapshot().await?` to retrieve the name, origin count, state (`closed`, `open`, or `half_open`), and total failures for each active service. The list omits URLs.

GET requests have a default three-second deadline, including the body read, and a 1 MiB body limit. Transport errors, timeouts, and HTTP 5xx responses count as failures. The caller receives 4xx responses directly. An oversized body returns `Error::BodyLimit` without penalizing the circuit. The client ignores environment proxies and never follows redirects.

To change the limits, pass a policy to `Discovery::new`. For independent operations, maintain one `CircuitBreaker` per dependency and call `breaker.call(|| minha_operacao()).await`. The operation must be asynchronous and return a `Result`. Only `Err` and timeouts count as failures. Canceling the local wait does not reverse server-side effects.

```rust
use arara::{circuit::CircuitPolicy, discovery::Discovery};
use std::time::Duration;

let policy = CircuitPolicy::new(5, Duration::from_secs(10), Duration::from_secs(2))?;
let d = Discovery::new(None, "loja", Some("catalogo=https://api.example"), policy)?;
```

## Operate the registry

Every dynamic lookup reads active registrations from Redis. A Lua script uses the server clock and removes expired leases before reading or updating the sorted set `<prefixo>:discovery:v1`. Each prefix supports up to 1,024 registrations. Simultaneous registrations for the same origin have independent IDs. A Redis error or a timeout after 500 ms aborts the lookup, even in a mixed configuration. This failure does not count against the target service.

Restrict registry writes to trusted processes. Use `rediss://` for remote connections and control outbound traffic. Retrieve credentials from a secrets manager. The script requires `EVAL`, `TIME`, `ZREMRANGEBYSCORE`, `ZRANGE`, `ZREM`, `ZSCORE`, `ZCARD`, `ZADD`, and `PEXPIREAT`. Define names and paths in code or trusted configuration. Never accept destinations supplied by HTTP clients.

Run the integration test against a disposable Redis instance to check expiration, automatic renewal, removal, and isolation between prefixes.

```sh
ARARA_REDIS_TEST_URL=redis://127.0.0.1:6379/0 \
  cargo test --locked -p arara --no-default-features --features discovery \
  --lib redis_live_discovery -- --ignored
```
