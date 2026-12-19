# Distributed rate limiting

**English** · [Português (Brasil)](pt-BR/rate-limit.md) · [All guides](README.md)

To allow up to 60 requests per minute, configure all replicas with the same Redis server, logical database, prefix, limit and window duration. Use a different prefix for each application and environment.

```sh
export ARARA_REDIS_URL=redis://127.0.0.1:6379/0
export ARARA_REDIS_PREFIX=loja:dev
export ARARA_RATE_LIMIT=60
export ARARA_RATE_WINDOW_SECONDS=60
```

`ARARA_RATE_LIMIT` accepts integers from 1 to 4294967295. Unset it to disable the limiter. Setting a limit requires `ARARA_REDIS_URL`. A window lasts from 1 to 86400 seconds and defaults to 60 seconds. Empty or invalid values prevent startup. Connection and prefix settings follow the [Redis cache](redis.md) rules.

## Counting requests and HTTP responses

Redis maintains a fixed window for each combination of tenant, principal and resource. The first request starts the window. Each request the limiter accepts consumes one unit, even if the handler later returns an error. Requests over the limit do not extend the window. As with any fixed window, a client can concentrate requests at the end of one window and the start of the next.

| Header | Value |
| --- | --- |
| `X-RateLimit-Limit` | Request budget for the window |
| `X-RateLimit-Remaining` | Units remaining after this decision |
| `X-RateLimit-Reset` | Reset time in Unix seconds, calculated using the Redis clock and rounded up |
| `Retry-After` | On HTTP 429, seconds to wait before retrying, with a minimum of 1 |

Exceeding the quota returns **429**. If the quota check cannot complete within 500 ms, the request ends with **503**. In that case, the application requires a confirmed quota before proceeding, even when the read cache would allow a database fallback. An operation that timed out may still have consumed a unit on the server.

## Apply a filter to custom routes

Enable the `redis` feature. The following function takes a subapplication whose first filter authenticates the request, checks tenant access and inserts an `Identity` extension. Run the limiter before reading the cache and executing the handler. Mount the subapplication only on routes that share the policy.

```rust
use arara::{App, IntoResponse, axum::http::StatusCode, rate_limit::RateLimiter};

#[derive(Clone)]
struct Identity { tenant: String, subject: String }

fn reports(app: App, limiter: RateLimiter) -> App {
    app.middleware(move |request, next| {
        let limiter = limiter.clone();
        async move {
            let Some(id) = request.extensions().get::<Identity>().cloned() else {
                return StatusCode::UNAUTHORIZED.into_response();
            };
            match limiter.check(&id.tenant, &id.subject, "relatorios").await {
                Ok(quota) => {
                    let mut response = next.run(request).await;
                    quota.apply(response.headers_mut());
                    response
                }
                Err(error) => error.into_response(),
            }
        }
    }).get("/relatorios", || async { "ok" })
}
```

Create the limiter once with `RateLimiter::from_env()?` or `RateLimiter::new(url, prefix, 60, 60)?`. The first constructor returns `Option<RateLimiter>`. The second requires an explicit policy. Clones share the multiplexed connection. Rustdoc also compiles the example above in [src/rate_limit.rs](../src/rate_limit.rs).

Use a stable, verified identity, such as the issuer and `sub` authenticated by [Keycloak](keycloak.md). Identify the resource by a constant name. Using the full URL as a key would let clients create new quotas by varying parameters or IDs. To share a single quota among all users of a tenant, use a constant for `principal`. On public endpoints, an IP address represents the client only when obtained from the direct connection or a trusted proxy that overwrites forwarded headers. The limiter does not interpret `X-Forwarded-For`.

## Operation and testing

An [EVAL](https://redis.io/docs/latest/develop/programmability/eval-intro/) call makes the decision atomically for one key. Allow `EVAL`, `GET`, `SET`, `INCR`, `PTTL` and `TIME` in the service's ACL, along with the connection commands. Keys use the prefix followed by `:rate:v1:` and a SHA-256 digest of the three identifiers. Redis stores the counter and expiration time. Reserve memory for quotas. Key eviction, flushing the database or data loss during failover can reset a window early.

Run the following command against a disposable Redis instance. The test uses two independent clients, sends 64 concurrent requests against a quota of eight and checks isolation across tenants, users and resources. It then verifies window expiration and renewal.

```sh
ARARA_REDIS_TEST_URL=redis://127.0.0.1:16379/0 \
  cargo test --locked -p arara --no-default-features --features redis \
  --lib rate_limit::tests::redis_live -- --ignored
```
