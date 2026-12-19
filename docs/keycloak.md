# Role-based access control with Keycloak

**English** · [Português (Brasil)](pt-BR/keycloak.md) · [All guides](README.md)

The `keycloak` feature lets the API validate Keycloak JWT access tokens locally, without contacting the server on every request. You can enable it on its own or through `crud`. The `auth` feature also supports OIDC sign-in with a session cookie. A browser session alone does not authorize a Bearer request.

## Configure an API

1. Create or select the API's OIDC client in the realm. This example uses the `loja` client in the `comercio` realm.
2. Create a role for each operation on the API client. Assign the roles to a user, group or service account. Restrict the requesting client's scopes to the roles it needs.
3. Check that the client role mapper populates `resource_access.loja.roles` in the access token. If `loja` is missing from the audience, add it with the **Audience** mapper. The API rejects tokens that lack its audience even if they carry the required role.
4. Configure the service with the exact realm URL from `iss`, without a trailing slash. Keep any context path prefix, such as `/auth`. Use HTTPS in production. HTTP is accepted only on loopback.

```sh
export ARARA_KEYCLOAK_ISSUER=https://sso.example.org/realms/comercio
export ARARA_KEYCLOAK_AUDIENCE=loja
export ARARA_KEYCLOAK_CLIENT_ID=loja
unset ARARA_DEV_NO_AUTH
cargo run -- serve
```

The client ID is optional and defaults to `ARARA_KEYCLOAK_AUDIENCE`. If the API audience differs from the client ID, supply both. The verifier uses the realm's public key and requires neither administrative credentials nor a client secret.

For the generated `/produtos` resource, grant roles according to the operations each principal needs.

| Method | Path | Client role |
| --- | --- | --- |
| GET and HEAD | `/produtos` and `/produtos/{id}` | `produtos:read` |
| POST | `/produtos` | `produtos:write` |
| PUT | `/produtos/{id}` | `produtos:write` |
| DELETE | `/produtos/{id}` | `produtos:delete` |

The `/docs` and `/openapi.json` endpoints are public by default. For internal catalogs, restrict access at the proxy or in a global filter.

Send an access token obtained by the client application. In Swagger UI, select **Authorize** and paste only the access token value. For a local test with `ACCESS_TOKEN` already set, pass the header to curl through standard input.

```sh
printf 'Authorization: Bearer %s\n' "$ACCESS_TOKEN" |
  curl -i --header @- http://127.0.0.1:3000/produtos
```

A missing or invalid token produces a 401 response with `WWW-Authenticate: Bearer`. A valid token without permission produces 403. If no valid issuer keys are available, the API returns 503. The response body's `erro` field contains a generic message.

With [multi-tenancy](tenants.md), also assign `tenant:<id>` on the same client. Opening a WebSocket or SSE subscription and issuing a ticket both require the resource's read permission. The stream honors the token's expiration time.

## Protect a custom route

```rust
use arara::{App, axum::Extension, keycloak::{Keycloak, Principal}};

let auth = Keycloak::from_env()?;
let painel = App::new()
    .before(auth.require("realm:auditor"))
    .get("/eu", |Extension(usuario): Extension<Principal>| async move {
        usuario.sub
    });
let app = App::new()
    .get("/health", || async { "ok" })
    .mount("/auditoria", painel.into_router());
```

The `require` filter protects all routes in the subapplication. Here, `/auditoria/eu` requires `auditor` in `realm_access.roles` and `/health` remains public. Without the `realm:` prefix, `require` and `authorize` check only the configured client's roles. CRUD uses `authorize_client`, which treats the full name as a literal client role.

Use the `(issuer, sub)` pair to identify the principal in your application's access controls. Role checks authorize an operation. Your application must enforce record ownership and organization or tenant boundaries, including when choosing cache keys.

## Token validation and key rotation

The verifier requires an RS256 signature, a `kid`, a payload `typ` of `Bearer`, the expected issuer, a matching audience, a nonempty subject and an expiration time in the future. It checks `nbf` when present, with no clock skew allowance. Synchronize the API and issuer clocks. The maximum token size is 32 KiB, subject to any tighter header limits imposed by the proxy or HTTP server.

The API fetches the JWKS from `{issuer}/protocol/openid-connect/certs` with a 256 KiB limit and no redirects. It caches keys in memory for up to five minutes. A new `kid` can trigger a refresh, with a minimum of five seconds between fetches. During that interval, the first request using a newly introduced key may receive 401. If the refresh fails, expired keys cannot authorize requests.

Local verification does not check session state in Keycloak. Revoking a session or changing roles may take effect only when the access token expires. Configure short-lived tokens to reduce this window. If your service requires immediate revocation, add a session check or token introspection before granting access.

## Local verification

```sh
cargo test --locked -p arara --no-default-features --features keycloak --lib keycloak
```

The tests generate an ephemeral RSA key and simulate the certificate endpoint on loopback. They cover altered signatures, audience, issuer, expiration, roles, rotation and failures to load keys.

See the official Keycloak documentation on the [certificate endpoint](https://www.keycloak.org/securing-apps/oidc-layers), [role and scope administration](https://www.keycloak.org/docs/latest/server_admin/) and [protocol mappers](https://www.keycloak.org/admin-api/protocol-mappers).
