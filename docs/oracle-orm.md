# Arara ORM with Oracle

**English** · [Português (Brasil)](pt-BR/oracle-orm.md) · [All guides](README.md)

The Oracle executor uses the `arara-db` pool. The OCI driver runs queries and conversions in the session's blocking task. Each transaction keeps the same connection until commit or rollback. A service can use the database and ORM crates independently of the web server.

## Setup and read test

1. Configure Oracle Client or Instant Client Basic 19c or later for the same architecture as your application. Verify the native library and Oracle Net configuration in the process that will run the test.
2. Supply `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD`, and `ARARA_ORACLE_DSN` as described in the [database guide](bancos.md). For TCPS, use your environment's service name and certificate trust chain. An example DSN is `tcps://oracle.example.org:2484/APP_PDB`.
3. From the workspace root, run the adapter tests and then the read query with your environment's credentials.

```sh
cargo test --locked -p arara-orm --no-default-features --features oracle --lib ora::tests
cargo test --locked -p arara-orm --no-default-features --features oracle --lib oracle_values_live -- --ignored
```

The first command checks local type mappings. The second runs a single `SELECT` against `DUAL` and checks results across ten type families, including Unicode, nulls, and integers beyond the exact integer range of an `f64`. It requires no permission to create tables. Validating CRUD and migrations requires a separate test in a disposable schema with DDL privileges and a storage quota.

## Type mappings

| Rust type | Suggested Oracle column | Behavior |
| --- | --- | --- |
| `i64` | `NUMBER(19,0)` | Must fit in a signed 64-bit integer |
| `i32` | `NUMBER(10,0)` | Must fit in a signed 32-bit integer |
| `bool` | `NUMBER(1,0)` | Add a constraint allowing only 0 and 1. Other values cause read errors |
| `String` | `VARCHAR2(n CHAR)` | Check that the database character set supports your Unicode text |
| `Vec<u8>` | `RAW(n)` | Transfers bytes directly, including zero bytes |
| `Decimal` | `NUMBER(p,s)` | Binds numeric values as decimal digits. Reads require a value that `rust_decimal` can represent |
| `f64` | `BINARY_DOUBLE` | Rejects NaN and infinity on input |
| `NaiveDateTime` | `TIMESTAMP(6)` | Stores microseconds without a time zone. Also reads `DATE` |
| [`Uuid`](tipos.md) | RAW(16) | Requires 16 bytes in network byte order |
| [`Json`](tipos.md) | VARCHAR2(4000 BYTE) | Accepts an object, an array, or the JSON literal null at the root |
| `Option<T>` | Nullable column of the corresponding type | `None` produces a typed NULL parameter |

Oracle treats a zero-length string as NULL. To prevent silent data loss, the adapter rejects empty text and empty byte vectors in bind parameters. Use `None` for missing values and null predicates in queries. Observe the limits imposed by the service, character set, and `MAX_STRING_SIZE`. The binary API uses RAW and does not stream LOBs.

The driver binds `Decimal` as an Oracle NUMBER and sends decimal digits to OCI without converting them to floating point. Reads use `Decimal::from_str_exact`. Choose precision and scale before writing because the server may round values to a column's smaller scale. Adopt a consistent time zone convention in your application. The adapter rejects mappings from time zone-aware columns to timestamps without a time zone.

## Identity columns and transactions

For a database-generated `i64` key, the ORM places an output parameter at the end of the statement.

```sql
INSERT INTO produtos (nome, preco) VALUES (:1, :2) RETURNING id INTO :3
```

The driver requires exactly one affected row and reads the ID in the same statement. In handwritten SQL, parameters follow their order of appearance in the statement. A colon followed by a number identifies a bind parameter. Omit the SQL*Plus command terminator when sending a single SQL statement to OCI.

Reserve ordinary transactions for reversible DML. Oracle commits before a syntactically valid DDL statement and again after successful DDL. Run migrations as a separate step. If the history marks a version as `dirty_up` or `dirty_down`, inspect the database objects and migration history before recovering the run. A rollback cannot undo committed DDL.

## References

- [Oracle Database 19c nulls](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/Nulls.html)
- [Oracle Database 19c COMMIT and DDL](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/COMMIT.html)
- [Oracle driver 0.6.3 ToSql](https://docs.rs/oracle/0.6.3/oracle/sql_type/trait.ToSql.html) and [Statement::returned_values](https://docs.rs/oracle/0.6.3/oracle/struct.Statement.html#method.returned_values)
- [Exact decimal conversion](https://docs.rs/rust_decimal/latest/rust_decimal/struct.Decimal.html#method.from_str_exact)
