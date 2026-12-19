# Distributing Arara 1.0.0

**English** · [Português (Brasil)](pt-BR/publicacao.md) · [All guides](README.md)

Git dependencies retain the package names used in the [repository](https://github.com/maquineh/arara). Another project owns `arara` and `arara-macros` on crates.io. The distribution workspace uses the names below to avoid collisions.

| Planned package | Version | Purpose |
| --- | --- | --- |
| `arara-web` | 1.0.0 | Web framework imported as `arara` |
| `arara-web-macros` | 1.0.0 | Macros re-exported by the framework |
| `arara-cli` | 1.0.0 | The `arara` executable |
| `arara-db` | 0.4.0 | PostgreSQL and Oracle drivers |
| `arara-orm-derive` | 0.4.0 | Model derive macro |
| `arara-orm` | 0.4.1 | Standalone ORM |

The framework is available under [MIT](../LICENSE-MIT) or [Apache-2.0](../LICENSE-APACHE), at your option. The bundled Swagger UI components retain their [third-party notices](../src/swagger/NOTICE). The Operator is a deployment binary in a separate workspace.

**Public release is pending.** A dry run does not reserve names. Until the packages are published, run `cargo install --locked --path crates/arara-cli` and `arara new loja --arara-path "$PWD"` from the checkout.

## Verify the packages locally

Start at the root of the release checkout on Linux. Install Bash, Python 3.11 or later, Cargo 1.98, tar, C and C++ compilers, Make, pkg-config, and development packages for OpenSSL and zlib.

```sh
cargo test --locked --workspace --all-features
cargo test --locked --manifest-path operator/Cargo.toml
bash release/publish.sh check
bash release/publish.sh --dry-run
```

The repository manifests use `publish = false` to prevent accidental publication under conflicting names. The [staging script](../release/stage.py) prepares a temporary workspace with exact versions for internal dependencies, licenses, CLI assets, examples and framework resources. It excludes environment files, credentials, the Git directory and load reports. Find the packages under `target/package` or the equivalent directory under `CARGO_TARGET_DIR`.

The [consumer test](../release/smoke.sh) extracts all six `.crate` archives, installs the CLI, generates an application and connects the local packages through `[patch.crates-io]`. It compiles the examples, exports both contracts and generates both SDKs. The `--dry-run` option also checks the official index and simulates `cargo publish`.

## Publish to crates.io

Publishing makes package contents public even if the GitHub repository is private. For the first release, use a maintainer account with a verified email address and a crates.io token authorized to create all six packages. Inject `CARGO_REGISTRY_TOKEN` through a secret manager. Keep the value out of shell history, tracked files and command-line arguments.

Run `bash release/publish.sh --publish` from the reviewed checkout. The script requires the credential, reruns verification and uploads the workspace. If only some packages reach the registry, check versions and ownership before retrying.

The [manual workflow](../.github/workflows/arara-release.yml) offers `simular` (dry run), `oracle19c` (database validation) and `publicar` (publish). Select tag `v1.0.0` for the last two operations. Publishing uses the protected `crates-io` environment and the `CARGO_REGISTRY_TOKEN` secret. The [Oracle 19c checks](oracle19c.md) run independently. Pushing a commit or tag does not trigger publication.

## Use the registry packages after publication

After verifying package names and ownership in the index, install the CLI with `cargo install arara-cli --locked --version 1.0.0`. For a new project, use `arara new loja --registry`. The generated application declares the dependency as follows.

```toml
[dependencies]
arara = { package = "arara-web", version = "1.0.0", default-features = false, features = ["platform", "postgres"] }
```
