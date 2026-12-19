# Feature flags and resilience

**English** · [Português (Brasil)](pt-BR/policies.md) · [All guides](README.md)

A feature flag controls who can use a feature. A resilience policy limits the resources spent calling another service. You can use either independently. Run the [local example](../examples/policies.rs) from the framework root.

```sh
cargo run --locked --no-default-features --features flags --example policies
```

## Roll out a route in stages

In a [generated API](cli.md) with Keycloak configured, this example enables the query for about 20% of subjects in the `acme` tenant. The client needs both the `produtos:read` and `tenant:acme` roles. Use a trusted destination that accepts the token's audience.

```sh
export ARARA_SERVICES='catalogo=https://catalogo.example.org'
export ARARA_FLAGS='{"consulta.v2":{"enabled":true,"tenants":["acme"],"percentage":20}}'
export ARARA_GATEWAY_ROUTES='[{"prefix":"/gateway/consulta","service":"catalogo","upstream_path":"/produtos","methods":["GET"],"role":"produtos:read","tenant":true,"forward_bearer":true,"flag":"consulta.v2"}]'
export ARARA_RESILIENCE='{"catalogo":{"max_concurrent":32,"attempts":3,"timeout_ms":800,"total_ms":2500,"backoff_ms":40}}'
cargo run -- serve
```

The [gateway](gateway.md) checks permissions before evaluating the flag. If the rule is disabled, missing, or excludes the caller, the gateway returns 404 without contacting the destination. Public routes ignore identity headers when evaluating flags. A route without `tenant:true` receives no tenant ID for this decision. Direct REST endpoints require their own access policies.

### Rule format

```json
{
  "ofertas": true,
  "promocao": false,
  "consulta.v2": {
    "enabled": true,
    "tenants": ["acme"],
    "subjects": ["cliente-42", "cliente-51"],
    "percentage": 100
  }
}
```

Optional lists use exact matching. A missing or empty list imposes no restriction. When a rule specifies several filters, the caller must match all of them.

For percentages from 1 to 99, the selection uses a stable value derived from the flag name, tenant, and verified `sub`. The same inputs produce the same decision across requests. Partial rollouts exclude callers without a subject. Zero disables the rule, and 100 includes everyone who passes the filters. The actual percentage can vary in small groups.

The configuration supports up to 256 rules in 64 KiB. Names may contain up to 80 ASCII letters, digits, periods, hyphens, and underscores. Application code can extract `Inject<Flags>` under `serve` or register `app.service(Flags::from_env()?)` on a custom server. Use attributes from an authenticated identity.

```rust
use arara::flags::Flags;

let flags = Flags::from_json(r#"{"beta":{"enabled":true,"tenants":["acme"]}}"#)?;
assert!(flags.enabled("beta", Some("acme"), Some("42")));
flags.replace(r#"{"beta":false}"#)?;
assert!(!flags.enabled("beta", Some("acme"), Some("42")));
```

The `replace` method publishes a validated configuration to all clones in the process. On error, the previous configuration stays active. The application reads the environment variable at startup. Deploy the same version to every replica to keep selection consistent. Flags never grant permissions.

## Retries, bulkheads, and timeouts

`ARARA_RESILIENCE` maps policies to exact service names in the [catalog](discovery.md). Each entry creates a concurrency limit shared by the catalog's clones and its gateway within the same process. Each service has its own pool of permits. Services with no entry keep the default behavior of one call through the existing circuit breaker.

| Option | Default | Rule |
| --- | ---: | --- |
| `max_concurrent` | 64 | 1 to 65,535 operations per process, including those waiting between attempts. Calls fail immediately when no permit is available |
| `attempts` | 1 | 1 to 8 total attempts, including the initial call |
| `timeout_ms` | 3000 | Per-attempt deadline in milliseconds, from 1 to `total_ms` |
| `total_ms` | 6000 | Overall budget of 1 to 300,000 ms, including discovery, retries, and waits |
| `backoff_ms` | 50 | Cap on the first wait, from 1 to 60,000 ms. The cap doubles up to 60 seconds. Each delay is chosen randomly from the upper half of the window |

Only gateway `GET` and `HEAD` requests and calls to `Discovery::get` support automatic retries. Eligible failures include transport errors, timeouts, and upstream 502, 503, and 504 responses. The gateway also maps incompatible responses to 502. A 4xx response, including 429, never triggers a retry. Each attempt selects an origin again. An open circuit or lack of an available instance ends the operation. The gateway returns 503 when the concurrency limit is reached and 504 when the deadline expires.

The default circuit breaker's three-second deadline still applies to each call, along with any external HTTP deadlines. A shorter policy timeout may cancel the call before the circuit breaker records a failure. The policy can limit only asynchronous work that yields control to the runtime. A deadline cannot undo changes already started at the destination.

Outside the gateway, `arara::resilience::Policy::once` applies concurrency and time limits to a single operation. The `Policy::retry` method takes a function that recreates the operation and a predicate that identifies transient errors. It also retries timeouts up to the attempt limit. Use `retry` only for operations that are safe to repeat. The bulkhead deliberately has no queue, leaving callers to decide how to handle `Failure::Busy`.

## Tests

```sh
cargo test --locked --no-default-features --features flags --lib flags::
cargo test --locked --no-default-features --features gateway --test gateway --test resilience
```
