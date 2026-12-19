# Schema-based multi-tenancy

**English** · [Português (Brasil)](pt-BR/tenants.md) · [All guides](README.md)

The generated API shares a connection pool and qualifies table names in each query. For example, `GET /produtos/1` can query either `loja_a.produtos` or `loja_b.produtos`. The server configuration supplies the physical schema name. The HTTP header selects a logical identifier subject to authorization.

## Configure two tenants

1. Create the `loja_a` and `loja_b` schemas and grant the database users the necessary permissions before running `plan` for the first time. In Oracle, the schema corresponds to the owning user. For local PostgreSQL, the [Compose guide](docker.md) covers provisioning. Use separate deployment accounts in production.
2. Configure [Keycloak](keycloak.md). To grant read access to `acme` only, assign the `tenant:acme` and `produtos:read` client roles. To allow access to both tenants, also grant `tenant:bravo`. Use `produtos:write` and `produtos:delete` to authorize the other operations.
3. With the database and issuer configured, run these commands from the root of the generated application.

```sh
export ARARA_TENANTS=acme:loja_a,bravo:loja_b
unset ARARA_DEV_NO_AUTH
cargo run -- plan
```

Review the schema-qualified tables in the plan. Then run `cargo run -- migrate` and `cargo run -- serve` against a test database. The additive migration runs one operation per resource and schema. The operations span multiple transactions, so a failure may leave earlier changes in place. Fix the cause and check the plan again. Arara does not automatically copy existing data from `public`.

Use an access token valid for the API's audience.

```sh
printf 'Authorization: Bearer %s\nX-Tenant-ID: acme\n' "$ACCESS_TOKEN" |
  curl -i --header @- http://127.0.0.1:3000/produtos
```

| Condition | Response |
| --- | --- |
| Missing or invalid token | 401 |
| Token lacks the role for the operation | 403 |
| Missing, repeated or malformed header when tenants are enabled | 400 |
| Unknown tenant ID or insufficient tenant permissions | 403 |
| Header supplied when multi-tenancy is disabled | 400 |

Operation roles apply to **all** tenants accessible to the same identity. To allow writes in one tenant and reads only in another, add a policy for each combination of tenant and operation or use tokens with different scopes. CRUD does not enforce record ownership.

Identifiers can be up to 63 bytes long. They must start with a lowercase ASCII letter and can include lowercase ASCII letters, digits and underscores. Logical names also allow hyphens. The names `read`, `write` and `delete` are reserved to avoid collisions with roles for a resource named `tenant`. The server rejects duplicate names and schemas, qualified names and reserved schemas. Avoid SQL reserved words. Leaving the variable unset keeps the default schema mode. An empty variable is invalid. Development mode without authentication does not support tenants.

## Use tenants in custom handlers

The `Keycloak::require` filter puts the authenticated `Principal` in the request extensions. Register `Tenants::from_env()?` and the pool with `App::service`, then select the service in the protected handler.

```rust
use arara::{
    Inject, IntoResponse, axum::{Extension, http::HeaderMap, response::Response},
    crud::CrudService, keycloak::Principal, orm::Database, tenant::Tenants,
};

async fn escopo(
    headers: HeaderMap,
    Extension(user): Extension<Principal>,
    db: Inject<Database>,
    tenants: Inject<Tenants>,
) -> Response {
    let tenant = match tenants.resolve(&headers, Some(&user)) {
        Ok(value) => value,
        Err(error) => return error.into_response(),
    };
    let Ok(_service) = CrudService::new(&db, &tenant) else {
        return arara::axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    tenant.id().to_owned().into_response()
}
```

The [ORM](schema.md) leaves raw SQL unchanged. Use the authorized schema view for every query. Never trust schema names supplied by users, jobs or HTTP parameters. For isolation with independent credentials, the application needs separate pools. When reassigning a schema, review the roles, data and cache prefix.

## Cache, quotas and events

CRUD checks roles before consulting the [shared quota](rate-limit.md) and [cache](redis.md). Invalidation affects the resource's pages and items within that tenant. [Events](realtime.md) use separate channels for each tenant and resource on the API instance. A stream access ticket inherits the authorized scope, lets clients connect without the tenant header and expires within 30 seconds. With multiple replicas, route ticket issuance and redemption to the same replica. The [integration test](testes-api.md) uses the same product ID in two schemas and verifies reads with the same token on both replicas.
