# Validate Arara against Oracle Database 19c

**English** · [Português (Brasil)](pt-BR/oracle19c.md) · [All guides](README.md)

**Live validation is pending.** The OCI driver compiles, and SQL generation and type mappings have local coverage. The [validation script](../release/oracle19c.sh) runs 21 integration tests against a live server. It fails if any expected test is missing or fails to report success.

## Prepare a disposable environment

Use an isolated Linux runner with Rust 1.98, native build dependencies, Oracle Instant Client on the loader path and Oracle Net configured to trust the server's certificate chain. Set `TNS_ADMIN` to the client configuration directory, including the wallet when required. See [connections and pools](bancos.md).

In a test PDB, create a fresh user with an uppercase name such as `ARARA_TEST_1234` and an empty schema. Allow the user to connect, create tables and indexes in its own schema, and create sequences if needed. Give it a limited quota in a test tablespace.

The tests create and drop objects and can leave tables behind on failure. Keep administrative and application accounts out of the test run. The environment owner must dispose of the test user and schema afterward.

| Variable | Value |
| --- | --- |
| `ARARA_ORACLE_DSN` | Secret containing `tcps://host:2484/service` without credentials in the URL |
| `ARARA_ORACLE_USER` | Temporary username, supplied as a secret |
| `ARARA_ORACLE_PASSWORD` | Temporary password, supplied as a secret |
| `ARARA_ORACLE_TEST_SCHEMA` | Independently confirmed schema name matching the session user |

## Run the checks

Run `bash release/oracle19c.sh` from the repository root. The [probe](../examples/oracle19c.rs) first queries `PRODUCT_COMPONENT_VERSION.VERSION_FULL` and `SYS_CONTEXT`. It requires major version 19, TCPS confirmed by the session, a current schema matching the user and no objects in `USER_OBJECTS`. Only then does it create the identity table from [sql/oracle.sql](../sql/oracle.sql). Missing OCI libraries, mismatched identity or a failed query stops the run before DDL.

## Acceptance criteria

Archive the server version, commit and results of all 21 tests. Coverage includes connection pooling, types, OIDC login and identity linking, HTTP APIs, CRUD, transactions, savepoints, migrations, AutoMigrate, batch operations, relationships, soft deletion, telemetry, CQRS, concurrent Sagas and audit rollback. Cases run serially because they share a schema. Contention tests still exercise parallel pools internally.

For GitHub Actions, use a disposable runner with the `self-hosted`, `linux` and `oracle19c` labels. Configure the three secrets and schema confirmation variable in the `oracle19c` environment. Select the `oracle19c` operation on tag `v1.0.0`. This workflow runs on manual dispatch only.
