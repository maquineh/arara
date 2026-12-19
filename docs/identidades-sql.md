# Identity links in PostgreSQL and Oracle

**English** · [Português (Brasil)](pt-BR/identidades-sql.md) · [All guides](README.md)

With the `auth` feature and the corresponding driver enabled, `arara::db::Postgres` and `arara::db::Oracle` implement `arara::auth::IdentityStore`. Cloning a provider shares the application's connection pool. Choose one identity database per installation and use the same HMAC key across all instances. If you change the key without migrating the links, returning users will appear to be new users the next time they sign in.

## Setup

1. Configure the driver as described in [PostgreSQL and Oracle](bancos.md). Use a dedicated test schema to verify the installation.
2. Run your database's script once using the migration credentials. The scripts create the table and its unique indexes. Sign-in runs no DDL.
3. Make sure the application resolves `arara_identities` in the correct schema. In PostgreSQL, restrict `search_path` to trusted schemas. In Oracle, use the configured schema or a private synonym. Grant the application only `SELECT` and `INSERT` on this table, along with the privileges needed to connect and access the schema.
4. Create the pool once at startup. Pass the provider to the authentication component as its identity store. Links persist across restarts. The table does not store HTTP sessions.

The example uses the `auth` and `postgres` features. For Oracle, enable `oracle` and replace `Postgres` with `Oracle`.

```rust
use arara::{auth::{Auth, Provider}, db::Postgres};

async fn authentication(key: [u8; 32]) -> Result<Auth, Box<dyn std::error::Error>> {
    let pool = Postgres::from_env().await?;
    let google = Provider::google(
        &std::env::var("GOOGLE_CLIENT_ID")?,
        &std::env::var("GOOGLE_CLIENT_SECRET")?,
    );
    let origin = std::env::var("APP_ORIGIN")?;
    Ok(Auth::builder(&origin, key, pool).provider(google).build()?)
}
```

### PostgreSQL

From the project root, open a psql session connected to the target database and run the following commands. The first setting stops the script on the first error.

```psql
\set ON_ERROR_STOP on
\i sql/postgres.sql
```

### Oracle

From the project root, open a SQL*Plus session connected to the target schema and run the following script.

```sql
@sql/oracle.sql
```

## Data and concurrency

| Field | Contents | Limit |
| --- | --- | --- |
| `issuer` | Exact identifier of the configured issuer | 512 bytes |
| `subject_key` | HMAC encoded as unpadded URL-safe Base64 | 43 bytes |
| `user_id` | Random identifier of the local account | 43 bytes |

The store omits Brazilian taxpayer numbers (CPF), email addresses, provider tokens and client secrets. The stored values are still pseudonymous identifiers. Restrict access to the data and backups. In PostgreSQL, the `"C"` collation preserves case distinctions. In Oracle, `RAW` columns store the original bytes and avoid text conversions.

The primary key prevents two accounts from claiming the same issuer and subject pair. A second unique constraint allows only one identity from each issuer per account. The first sign-in creates the account ID. Linking another identity requires an existing account. The authenticated session determines the target account. Never let an HTTP client choose the `user_id` directly.

Concurrent sign-ins for the same identity resolve to the same owner. Attempting to transfer an existing identity returns `StoreError::Conflict`. On contention, PostgreSQL uses `ON CONFLICT DO NOTHING` followed by another read. Oracle handles `ORA-00001` within the transaction before reading again. Use the default `READ COMMITTED` isolation level. The contract assumes the framework only appends rows. Any future unlink operation will need to coordinate deletions with concurrent writes.

## Integration tests

Run `cargo test --test account_databases` to exercise the contract locally on SQLite. External tests use the provider's environment variables. Each run creates new fictitious users with random issuers under `.invalid`. Rows remain in the database, so the runtime user does not need `DELETE`. Use a disposable schema with the migration already applied. Run the command for your database.

```bash
ARARA_TEST_ACCOUNTS=1 cargo test --features postgres --test account_databases postgres_accounts -- --ignored
ARARA_TEST_ACCOUNTS=1 cargo test --features oracle --test account_databases oracle_accounts -- --ignored
```

The suite covers simultaneous sign-ins, attempts to link one identity to two accounts, conflicts between two identities from the same issuer, repeated links, case differences in issuer names, issuer lookups and rejection of nonexistent accounts.

## References

- [Transaction isolation in PostgreSQL](https://www.postgresql.org/docs/current/transaction-iso.html)
- [RAW data types in Oracle Database 19c](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/Data-Types.html)
- [Parameter types in the Oracle driver for Rust](https://docs.rs/oracle/0.6.3/oracle/sql_type/trait.ToSql.html)
