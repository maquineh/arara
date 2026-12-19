# Developer portal

**English** · [Português (Brasil)](pt-BR/portal.md) · [All guides](README.md)

Open `/portal` to explore the running application’s API. The page uses the contracts published by the service itself. Search, examples, and navigation work without a CDN or external internet access. The local server must be running to serve the files and contracts.

![Quick start with the product API contract, SDKs, and a sample request](portal.png)

[View the portal on a 390-pixel-wide screen](portal-mobile.png)

## Test locally without a database

From the repository root, run the [in-memory catalog](../examples/portal.rs).

```sh
cargo run --no-default-features --features portal --example portal
```

Open the [local portal](http://127.0.0.1:3110/portal). The first request to `/produtos` returns an empty page. Select `POST /produtos`, review the sample body, and run the cURL command in a second terminal. Repeat the first request to see the new product. The catalog holds up to 1,000 products, requires no credentials, and discards all records when the process exits.

To include GraphQL as shown in the screenshots, run `cargo run --features platform --example portal`. The example serves the SDL and resolves queries against the same catalog. Set `ARARA_PORTAL_DEMO_PORT` to change the port.

## Generated applications

In a [CLI-generated application](cli.md), keep the `platform` feature enabled and retain your database and authentication settings. After applying migrations, enable the portal at server startup.

```sh
ARARA_PORTAL=1 cargo run -- serve
```

If you also set `ARARA_GRAPHQL=1` in the same process, the GraphQL guide shows the SDL, the SDK generation command, and a version query for the CRUD schema. The two options are independent and disabled by default.

| Path | Contents |
| --- | --- |
| `/portal` | Quick start, reference pages, and local search with Ctrl+K or ⌘K |
| `/portal/openapi.json` | OpenAPI contract for the SDK generator |
| `/portal/schema.graphql` | SDL when the portal receives a GraphQL schema |
| `/docs` | Swagger UI registered by CRUD or `openapi::router` |
| `/openapi.json` | Contract used by Swagger UI |

The portal is public when enabled. Anyone who can reach the contracts can see routes, fields, and role names. For internal documentation, restrict access to `/portal`, `/portal/*`, `/docs`, `/docs/*`, and `/openapi.json` at the service ingress. Keep secrets out of contract titles, descriptions, and examples.

## From API reference to client

1. Search for an operation by path, method, name, or role. Each model link opens a list of required fields, types, constraints, and the JSON schema.
2. Review **Authentication** (**Autenticação**). In protected route examples, `$TOKEN` represents the [Keycloak](keycloak.md) access token and `$TENANT` identifies an [authorized tenant](tenants.md). The portal never asks for these credentials, runs the copied code, or queries API records.
3. Download the file from the **Contracts** (**Contratos**) menu. With the CLI installed, generate the corresponding client in a new file.

```sh
arara sdk openapi --input openapi.json --out sdk.ts
arara sdk graphql --input schema.graphql --out graphql.ts
```

The TypeScript examples use the client compiled to `sdk.js` or `graphql.js`. The client application supplies `token` and `tenant` when required. See the [SDK guide](sdk.md) to compile the client and export contracts without starting a server. Before making a write request, verify the URL, ID, and example values in the body.

## Integrate with a custom service

The `portal` feature includes `swagger`. Mount both routers at the root and use the same `resources` list and authentication settings as the service. The `protected` argument documents the required permissions. Your application must enforce them on the data routes.

```rust
use arara::{App, openapi, portal};

fn documentar(app: App, resources: &[openapi::Resource], protected: bool) -> App {
    let title = "Catálogo";
    let contract = openapi::document(title, resources, protected);
    app.merge(openapi::router(title, resources, protected))
        .merge(portal::router(title, contract, None))
}
```

Pass `Some(sdl)` in place of `None` to publish the schema. For CRUD applications with the `graphql` and `crud` features, `arara::graphql::crud_sdl(resources)?` produces the same SDL as the read-only server. The portal supports Arara’s OpenAPI 3.0 format, local references, and JSON bodies. Sample URLs use the browser’s current origin.

## Tests

```sh
cargo test --no-default-features --features portal --test portal
cargo build --features platform --example portal
python tests/portal_browser.py
```

The browser test requires Playwright for Python and Chromium. Use `CHROMIUM_BIN` to point to an installed executable and `ARARA_PORTAL_SCREENSHOTS` to save screenshots in an existing directory. The test starts a temporary catalog on loopback and checks copying examples, search, navigation, downloads, CRUD operations, and GraphQL queries when available. It covers viewport widths of 320, 390, 860, and 1420 pixels.
