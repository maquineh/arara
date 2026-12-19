# API compatibility in Arara 1.x

**English** · [Português (Brasil)](pt-BR/estabilidade.md) · [All guides](README.md)

The 1.x series preserves the public server API, the contracts of generated resources and the CLI's documented commands. Changes to your database, security settings or resource definitions can change your application's contract. Commit the exported files alongside your code so you can review those changes.

| Surface | Compatibility policy |
| --- | --- |
| Rust | The documented public types, methods, traits, macros and their signatures follow semantic versioning. Imports remain `arara` and `arara::orm` |
| HTTP | With the same resource and configuration, CRUD routes, success codes, error format, DTOs, pagination, `X-Request-ID`, tenant header and required roles remain compatible |
| GraphQL | Field names, types, nullability, arguments and string serialization of `ID` and `Long` stay consistent |
| CLI and SDKs | Documented commands and generated method names and parameters remain available for an identical contract. File formatting and field order can change |
| Data | Migrations are explicit. Review `plan` before running `migrate`. The server checks the schema at startup |

Patch releases contain fixes. Minor releases can add compatible functionality. Removing a stable API requires a major release and a migration guide. A security fix may reject previously accepted input. The release notes will document such a change.

The independent database and ORM crates follow their own 0.4.x versions. The 1.x contract excludes the [Operator's](operator.md) `arara.dev/v1alpha1` resource, dashboard HTML, diagnostic wording and internal third-party integrations.

## Review a change

The [consumer test](../tests/stable_api.rs) exercises the public Rust API and compares generated documents against the [REST](../tests/contracts/openapi.json) and [GraphQL](../tests/contracts/schema.graphql) baselines. It normalizes `info.version`. The end-to-end test checks that both `export` commands match what the [portal](portal.md) serves, even if Vault is unreachable during export.

```sh
cargo test --locked --all-features --test stable_api
cargo test --locked -p arara-cli
```

Run these commands from the repository root to regenerate the reference documents in a new temporary directory. The example configures two tenants and a rate limit. It requires no running services.

```sh
cargo build -p arara-cli --locked
base="$(mktemp -d)"
cli="${CARGO_TARGET_DIR:-$PWD/target}/debug/arara"
"$cli" new "$base/loja" --arara-path "$PWD"
cd "$base/loja"
"$cli" generate crud produto nome:string:max=120 preco:i64:min=0 ativo:bool
export ARARA_TENANTS=acme:loja_a,bravo:loja_b ARARA_RATE_LIMIT=60
cargo run -- export openapi > openapi.json
cargo run -- export graphql > schema.graphql
```

Review type changes, required fields, HTTP codes and permission scopes before updating a baseline. This comparison covers the reference resource. Keep integration tests for the clients your application actually serves.

## Upgrade from v0.9

1. Change your Git tag to `v1.0.0` or update your local checkout. Reinstall the [CLI](cli.md).
2. Generate a temporary application with the same driver. Compare `src/main.rs`, features and manifests. Keep your existing resources. To export without a database, call `app.export_from_args()?` before opening connection pools. For [Vault](vault.md), call `bootstrap_sync` before starting the Tokio runtime.
3. Enable [auditing](audit.md) when planning and applying migrations. Provide the audit key only to the server. Auditing, the portal and GraphQL are off by default.
4. Review who can access the portal. Generate the [SDKs](sdk.md), compile your clients and check the contracts before routing traffic to the new version.
