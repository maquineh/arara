# Swagger UI and OpenAPI

**English** · [Português (Brasil)](pt-BR/swagger.md) · [All guides](README.md)

Start a generated project with `cargo run -- serve`, then open [Swagger UI](http://127.0.0.1:3000/docs) or download [openapi.json](http://127.0.0.1:3000/openapi.json). These links use the default port. Arara generates an OpenAPI 3.0.3 document from the registered CRUD resources and embeds Swagger UI in the binary. The browser loads JavaScript, CSS, and the contract from the same origin.

## Test the routes

1. If Keycloak is enabled, select **Authorize** and paste only the access token. Swagger UI adds the `Bearer` prefix and clears the authorization when you reload the page.
2. Expand the resource and open `POST`. Select **Try it out**, edit the JSON, and execute the request. Use the `id` from the 201 response to retrieve, replace with `PUT`, or delete the record.
3. To explore pagination, open the collection’s `GET` operation. The default is `page=1&per_page=20`, with up to 100 items per page. The `X-Arara-Cache` response header reports `HIT`, `MISS`, or `BYPASS`.

Every input object requires all DTO fields and rejects extra properties, including `id`. The ID appears only in the output model. The schemas describe length constraints, numeric limits, and email format. A 422 response lists validation messages by field under `campos`. **Try it out** sends real requests to the configured database, so use test data for writes.

In protected mode, each operation declares the required client role in `x-keycloak-role`. For `/produtos`, reading requires `produtos:read`, creating and editing require `produtos:write`, and deleting requires `produtos:delete`. In unauthenticated local mode, the document omits the Bearer scheme and these roles.

The generated server makes `/docs`, `/docs/*`, and `/openapi.json` public. If the contract is internal, restrict these paths at the proxy or add a filter. The UI neither sends the specification to remote validators nor accepts query parameters that change the origin.

## CRUD options introduced in v0.6

The generated application’s contract includes `X-Tenant-ID` when tenant isolation is enabled and documents Redis rate limit errors. It also describes `POST /produtos/stream-ticket` and `GET /produtos/events`. The `x-websocket` extension gives the WebSocket connection path. Use the [client examples](realtime.md) to test long-lived streams. Swagger UI works best for HTTP requests with finite responses.

Use `openapi::crud_document` with the `crud` feature to export a contract with the same options. The `openapi::document` function remains available for the five basic HTTP operations.

## Serve documentation independently

The `swagger` feature works without a database, Redis, or Keycloak. To publish the contract for an existing resource that follows Arara’s CRUD conventions, register the router at the application root.

```rust
use arara::{App, openapi::{self, Field, Kind, Resource}};

let produto = Resource {
    name: "Produto",
    path: "/produtos",
    fields: &[Field {
        name: "nome",
        kind: Kind::Text { min: 1, max: 120, email: false },
    }],
};
let app = App::new().merge(openapi::router("Loja", &[produto], true));
```

The final argument indicates whether the endpoints require authorization. When using the documentation router separately, implement the corresponding handlers and filters. Use `openapi::document("Loja", &[produto], true)` to access the JSON without starting a server. The `info.version` field identifies the Arara version that generated the document. CRUD applications include the router automatically.

## Distribution

The files in [src/swagger](../src/swagger) come from [swagger-ui-dist 5.36.0](https://registry.npmjs.org/swagger-ui-dist/-/swagger-ui-dist-5.36.0.tgz). The package was verified against the npm integrity value `sha512-Lt6/Kb0gXmLdiabLhvso4VdJP9V7qJWB0zh0gzeXUV3+CMOTzMmvpJRSXN7EAjfwixwmoi9ezDbLHiexC7lA9A==`. The original JavaScript and CSS files are gzip-compressed. Arara supplies its own HTML and initialization code. The directory includes the [license](../src/swagger/LICENSE), [notices](../src/swagger/NOTICE), and [licenses for bundled dependencies](../src/swagger/swagger-ui-bundle.js.LICENSE.txt).

See the [Swagger UI configuration reference](https://swagger.io/docs/open-source-tools/swagger-ui/usage/configuration/) and the [OpenAPI 3.0.3 specification](https://spec.openapis.org/oas/v3.0.3.html).
