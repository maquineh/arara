# HashiCorp Vault

**English** · [Português (Brasil)](pt-BR/vault.md) · [All guides](README.md)

Arara loads a [KV v2](https://developer.hashicorp.com/vault/api-docs/secret/kv/kv-v2) secret before opening the PostgreSQL or Oracle connection pools. The [CLI](cli.md) includes this integration in projects using `platform`, which is enabled by default. The `plan`, `migrate` and `serve` commands use Vault. Local OpenAPI and GraphQL contract exports work offline without credentials.

## Configure a service

Reserve a separate path for each service and environment. For example, in the `secret` mount, store an object with `ARARA_POSTGRES_URL` and `ARARA_AUDIT_KEY` at `producao/loja`. Use nonempty, single-line strings. Follow the [database driver](bancos.md) and [auditing](audit.md) requirements. Restrict write access to this path because anyone who can change the URLs controls where the application connects.

The application identity needs only read access to the data path. This minimal HCL policy grants that access for the example.

```hcl
path "secret/data/producao/loja" {
  capabilities = ["read"]
}
```

Restrict access to the token file to the application process and mount the Vault CA as read-only. Run the commands below from the generated application directory with Keycloak already configured for `serve`.

```sh
export ARARA_VAULT_ADDR=https://vault.example.org:8200
export ARARA_VAULT_CA=/run/vault/ca.pem
export ARARA_VAULT_PATH=producao/loja
export ARARA_VAULT_TOKEN_FILE=/run/vault/token
export ARARA_VAULT_REQUIRED=ARARA_POSTGRES_URL,ARARA_AUDIT_KEY
export ARARA_AUDIT=1
cargo run -- plan
cargo run -- migrate
cargo run -- serve
```

The default mount is `secret`. Set `ARARA_VAULT_MOUNT` to override it. The client adds `/v1/` and `/data/` when building the route. The address must be an HTTPS origin without a username, password, path or query. The mount and each path segment allow ASCII letters, digits, `_`, `-` and `.`. Empty segments, `.` and `..` are invalid.

For Oracle, set `ARARA_VAULT_REQUIRED=ARARA_ORACLE_USER,ARARA_ORACLE_PASSWORD,ARARA_ORACLE_DSN,ARARA_AUDIT_KEY` and store all four keys at the selected path. The runtime environment still needs to provide Oracle Client, the wallet and `TNS_ADMIN`.

## Authenticate on Kubernetes

Attach the read policy to a role in the [Kubernetes auth method](https://developer.hashicorp.com/vault/api-docs/auth/kubernetes). Restrict the role to the namespace, service account and audience of the projected JWT. In the previous example, replace the Vault token file with these settings.

```sh
unset ARARA_VAULT_TOKEN_FILE
export ARARA_VAULT_K8S_ROLE=loja
export ARARA_VAULT_K8S_MOUNT=kubernetes
export ARARA_VAULT_K8S_JWT_FILE=/var/run/secrets/arara/token
```

The example uses a projected volume at this path. If `ARARA_VAULT_K8S_JWT_FILE` is unset, the client reads `/var/run/secrets/kubernetes.io/serviceaccount/token`. The default auth mount is `kubernetes`. The client sends the JWT and role to `POST /v1/auth/kubernetes/login` and uses the returned client token only to read the KV secret. Use short-lived tokens. Startup requires no background renewal.

## Startup behavior

- The integration stays inactive when no `ARARA_VAULT_*` variables are present. Once active, an unknown option, incomplete configuration or two authentication methods will stop startup.
- The secret must contain at least one allowed key. `ARARA_VAULT_REQUIRED` is an optional comma-separated list. Required keys must come from Vault even if they already exist in the environment. Valid values from Vault replace existing values. All other variables remain unchanged.
- The client requires an available KV v2 version with a positive version number and an empty `deletion_time`. This rules out scheduled deletion too. Transport or access errors, unexpected responses, deleted secrets and disallowed keys stop startup before the database connection opens.
- TLS validation uses the system roots or only the PEM bundle specified in `ARARA_VAULT_CA`. The client ignores environment proxy settings and refuses redirects. Configure an address that serves reads directly. For local testing only, `ARARA_VAULT_DEV_HTTP=1` allows an HTTP origin with a loopback IP, such as `http://127.0.0.1:8200`.
- The connection timeout is 2 seconds and the total timeout per request is 5 seconds. Login and reading the secret are separate requests. The client accepts credentials up to 16 KiB, a PEM bundle up to 1 MiB and responses up to 128 KiB. Errors omit the body, address and credential.

| Purpose | Allowed KV keys |
| --- | --- |
| PostgreSQL | `ARARA_POSTGRES_URL` |
| Oracle | `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD`, `ARARA_ORACLE_DSN` |
| Redis and services | `ARARA_REDIS_URL`, `ARARA_CRON_REDIS_URL`, `ARARA_DISCOVERY_URL`, `ARARA_EVENT_BUS_URL` |
| Messaging | `ARARA_RABBITMQ_URL`, `ARARA_KAFKA_USERNAME`, `ARARA_KAFKA_PASSWORD` |
| Identity, auditing and endpoints | `ARARA_IDENTITY_KEY`, `ARARA_AUDIT_KEY`, `ARARA_METRICS_TOKEN`, `ARARA_GRPC_TOKEN` |

Generated commands call `arara::vault::bootstrap_sync()?` before starting Tokio. The function relaunches the same binary with the original arguments and the secrets in the new process's environment. It removes the `ARARA_VAULT_*` options to prevent a second lookup. On Unix, the PID stays the same. On other platforms, the original process waits for the child. Protect the executable against modification and call the function before starting threads or performing operations with external side effects.

**Rotation and exposure.** Restart replicas to load a new version. Privileged processes may read the environment and subprocesses may inherit it. Restrict diagnostics and dumps, avoid printing the environment and remove credentials when launching other executables. The client never adds the Vault token or JWT to the environment.

## Read values into memory

Custom applications can enable just the `vault` feature of the `arara` crate and call `Vault::read` in Tokio. Each read reopens the credential file. This approach keeps the values in memory and leaves the current process running.

```rust
use arara::vault::{Vault, VaultError};

async fn verificar_configuracao() -> Result<(), VaultError> {
    let vault = Vault::from_env()?.ok_or(VaultError::Configuration)?;
    let segredo = vault.read().await?;
    let _chave = segredo.get("ARARA_AUDIT_KEY").ok_or(VaultError::Secret)?;
    Ok(())
}
```

`Vault::from_options` accepts a `BTreeMap<String, String>` with the `ARARA_VAULT_` prefix omitted from option names. The `Secrets` type deliberately omits automatic formatting to avoid printing the whole collection.

## Reproduce the tests

From the repository root, run the Rust authentication, validation and error tests against loopback servers. The Python test requires the `vault` executable on PATH or the `--vault /caminho/do/vault` option. It starts and stops its own TLS-enabled Vault dev server, generates ephemeral credentials, creates a read policy and checks both success and failure cases. The Kubernetes login test uses a simulated server.

```sh
cargo test --locked --no-default-features --features vault --test vault
cargo build --locked --no-default-features --features vault --example vault
python3 tests/vault_live.py
```

To test a generated application too, add `--app /caminho/do/binario/loja` to the Python command. First build the PostgreSQL `produto` API in the [CLI guide](cli.md) with the `nome`, `preco` and `ativo` fields. Point `ARARA_TEST_PG_URL` at an empty, disposable `arara_test` database using a loopback IP and `?sslmode=require`. Set `ARARA_TEST_PG_CA` to the database CA. The test **creates tables and writes a product**. It checks the plan, migration, readiness, metrics access, write, read and HTTP audit event.
