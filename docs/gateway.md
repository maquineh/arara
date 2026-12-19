# API Gateway

**English** · [Português (Brasil)](pt-BR/gateway.md) · [All guides](README.md)

The gateway handles HTTP requests at configured prefixes under `/gateway/`. Each rule selects a service from the [discovery catalog](discovery.md), specifies the allowed methods, and sets the authorization requirements. Calls share the per-service circuit breaker used by `Discovery::get`. [Arara Admin](admin.md) reads counters for each rule.

## Test on loopback

Run the [example](../examples/gateway.rs) from the framework root. The process starts a catalog on an available local port and the gateway on port 3108.

```sh
cargo run --locked --no-default-features --features gateway --example gateway
```

In another terminal, request the collection, fetch a single item, then try a disallowed method.

```sh
curl -i http://127.0.0.1:3108/gateway/itens
curl -i http://127.0.0.1:3108/gateway/itens/42
curl -i -X DELETE http://127.0.0.1:3108/gateway/itens/42
```

The first two calls return 200. The gateway rejects DELETE with 405 and `Allow: GET` before the request reaches the catalog.

## Protected routes

In an application with the `platform` feature, configure [Keycloak](keycloak.md) and the services before running `serve`. This example separates reads from writes. Point the catalog at a trusted API that accepts the token's audience.

```sh
export ARARA_SERVICES='estoque=https://estoque.example.org,estoque=https://estoque-b.example.org'
export ARARA_GATEWAY_ROUTES='[
  {"prefix":"/gateway/consulta","service":"estoque","upstream_path":"/produtos",
   "methods":["GET","HEAD"],"role":"produtos:read","forward_bearer":true,"tenant":true},
  {"prefix":"/gateway/edicao","service":"estoque","upstream_path":"/produtos",
   "methods":["POST","PUT"],"role":"produtos:write","forward_bearer":true,"tenant":true}
]'
cargo run -- serve
```

The upstream service receives `GET /gateway/consulta/7?idioma=pt` as `GET /produtos/7?idioma=pt`. For this example, send a token with the `produtos:read` and `tenant:acme` client roles and the header `X-Tenant-ID: acme`. The upstream service must also validate the token and authorize access to the record. For dynamic discovery, set `ARARA_DISCOVERY_URL` and `ARARA_DISCOVERY_PREFIX` alongside the static list or in its place.

Leaving `ARARA_GATEWAY_ROUTES` unset keeps the gateway disabled. If set, it must contain a JSON array of 1 to 128 rules, up to 64 KiB in total. Startup fails on unknown fields, overlapping prefixes, duplicate methods, missing discovery configuration, or protected routes without Keycloak.

| Field | Usage |
| --- | --- |
| `prefix` | Literal path under `/gateway/` with no trailing slash. The rule matches the prefix and all its descendants |
| `service` | Logical service name. The trusted registry supplies the origin |
| `upstream_path` | Base path at the destination. Defaults to the service root. Prefer a specific subtree |
| `methods` | Required list of allowed methods chosen from `GET`, `HEAD`, `POST`, `PUT`, `PATCH`, and `DELETE`. Declare `HEAD` separately |
| `flag` | Optional [feature flag](policies.md) name. The gateway evaluates the flag after authentication and authorization |
| `role` | Exact Keycloak client role. Required for protected routes |
| `public` | Set to `true` only to expose a route without authentication. Incompatible with `role`, `tenant`, and `forward_bearer` |
| `forward_bearer` | If `true`, forwards the verified bearer token to the service. Off by default |
| `tenant` | If `true`, requires exactly one valid `X-Tenant-ID` and the `tenant:<id>` role. Forwards the ID only after authorization |

To use the gateway in your own server, enable the `gateway` feature. This example builds the routes without starting the CRUD API.

```rust
use arara::{App, discovery::Discovery, gateway::Gateway, keycloak::Keycloak};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let auth = Keycloak::from_env()?;
    let discovery = Discovery::from_env()?;
    let gateway = Gateway::from_env(Some(auth), discovery)?
        .ok_or("set ARARA_GATEWAY_ROUTES")?;
    App::new().merge(gateway.router()).run("127.0.0.1:3000").await?;
    Ok(())
}
```

Use `Gateway::from_json` to supply rules programmatically. Reserve the gateway prefixes when merging other routes. A proxy rule leaves local endpoints in the same process unprotected unless you secure them separately. Restrict direct access to upstream services and write access to the registry, especially when forwarding bearer tokens.

## Limits and response handling

- The gateway handles HTTP APIs with bounded bodies. Each request and response body has a 2 MiB limit. The gateway allows ten seconds to receive the incoming request. Applications can set lower limits. Use dedicated servers or handlers for gRPC, WebSocket, and SSE.
- The combined incoming path and query can contain up to 8,192 bytes. Path segments accept ASCII letters and digits, periods, hyphens, underscores, and tildes. The gateway rejects `.` and `..` segments, double slashes, and percent escapes in paths. Query parameters support percent encoding. Keep secrets out of URLs.
- Upstream paths beginning with the segments `admin`, `metrics`, or `gateway` are reserved. The internal HTTP client ignores environment proxy settings, disables automatic transport retries, and never follows redirects. Configure [ARARA_RESILIENCE](policies.md) to enable per-service GET and HEAD retries. Use HTTPS origins or HTTP on loopback.
- Upstream services can receive `Accept`, `Accept-Language`, `Content-Type`, HTTP conditional headers, and `Idempotency-Key`. The gateway strips cookies, client-supplied forwarding and identity headers, and fields listed in `Connection`. It can generate `traceparent` from the [active context](observability.md). The rule controls whether the gateway forwards authentication and tenant headers.
- Responses include `Cache-Control: no-store`. Where applicable, the gateway preserves the content type, validators, `Allow`, `Retry-After`, and Arara's three quota headers. It strips cookies, CORS policy headers, and `Location`. Clients should read the ID of a newly created resource from the response body.
- Upstream 4xx responses retain their bodies. A 5xx response counts as a service failure and keeps the original status while omitting the internal body. No available instance, a discovery failure, or an open circuit yields 503. A transport failure, oversized response body, encoded content, or redirect yields 502. A circuit breaker timeout yields 504. The upstream service may have applied a change before the timeout. Check the outcome or use idempotency before retrying a write.
- `snapshot()` reports the prefix, service, protection status, and local counts of incoming requests, 5xx errors, and 401/403 rejections. Totals include rejections before the upstream call and responses from the service. The dashboard omits origins, tokens, and role names.

## Validation

```sh
cargo test --locked -p arara --no-default-features --features gateway --test gateway
```

The [Rust test](../tests/gateway.rs) starts loopback servers and checks upstream selection, methods, headers, limits, circuit breakers, and response handling. The [integration test](../tests/gateway_e2e.py) uses two instances of the generated application, one with the gateway enabled, and the [disposable realm from the API testing guide](testes-api.md). It checks roles, when the gateway withholds or forwards bearer tokens, CRUD operations, and dashboard counters.
