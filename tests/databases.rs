//! Use somente em esquemas de testes descartáveis e com permissão de DDL.
//! Cada execução cria sua própria tabela e nunca limpa objetos preexistentes.
#![cfg(any(feature = "postgres", feature = "oracle"))]
use arara::db::{DbError, DbResult};

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "requer ARARA_POSTGRES_URL em um banco de testes"]
async fn postgres_live() -> DbResult<()> {
    use arara::db::Postgres;
    let db = Postgres::from_env().await?;
    let table = format!("arara_t_{:016x}", rand::random::<u64>());
    db.execute(
        &format!("CREATE TABLE {table} (id integer PRIMARY KEY, nome text NOT NULL)"),
        &[],
    )
    .await?;
    let result = postgres_roundtrip(&db, &table).await;
    db.execute(&format!("DROP TABLE {table}"), &[]).await?;
    result
}

#[cfg(feature = "postgres")]
async fn postgres_roundtrip(db: &arara::db::Postgres, table: &str) -> DbResult<()> {
    let insert = format!("INSERT INTO {table} (id, nome) VALUES ($1, $2)");
    let name = "Arara d'água";
    let copied = db.clone();
    let insert_one = insert.clone();
    // A future da transação deve poder ser enviada entre workers do Tokio.
    let changed = tokio::spawn(async move {
        copied
            .transaction(async move |tx| Ok(tx.execute(&insert_one, &[&1i32, &name]).await?))
            .await
    })
    .await
    .unwrap()?;
    assert_eq!(changed, 1);
    let rollback: DbResult<()> = db
        .transaction(async |tx| {
            tx.execute(&insert, &[&2i32, &name]).await?;
            Err(DbError::Aborted)
        })
        .await;
    assert_eq!(rollback, Err(DbError::Aborted));

    let dup = db.execute(&insert, &[&1i32, &name]).await.unwrap_err();
    assert!(matches!(dup, DbError::Postgres { sqlstate: Some(code) } if code == "23505"));
    let rows = db.query(&format!("SELECT nome FROM {table}"), &[]).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].try_get::<_, String>(0)?, name);
    assert!(
        db.query_opt(&format!("SELECT nome FROM {table} WHERE id = $1"), &[&2i32])
            .await?
            .is_none()
    );
    Ok(())
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "requer ARARA_POSTGRES_URL e permissão para pg_sleep em ambiente de testes"]
async fn postgres_live_limits() -> DbResult<()> {
    use arara::db::{PoolOptions, Postgres};
    use std::{env, time::Duration};
    let opts = PoolOptions {
        max_connections: 1,
        wait_timeout: Duration::from_millis(500),
        query_timeout: Duration::from_secs(1),
    };
    let ca = env::var("ARARA_POSTGRES_CA")
        .ok()
        .map(|path| std::fs::read(path).unwrap());
    let db = Postgres::connect_with_ca(
        &env::var("ARARA_POSTGRES_URL").unwrap(),
        opts,
        ca.as_deref(),
    )
    .await?;
    db.transaction(async |_| {
        assert_eq!(db.ping().await, Err(DbError::PoolTimeout));
        Ok(())
    })
    .await?;
    let timeout = db.query_one("SELECT pg_sleep(3)", &[]).await.unwrap_err();
    assert!(matches!(timeout, DbError::Postgres { sqlstate: Some(code) } if code == "57014"));
    db.ping().await
}

#[cfg(feature = "oracle")]
#[tokio::test]
#[ignore = "requer Oracle Client, ARARA_ORACLE_* e esquema de testes com quota"]
async fn oracle_live() -> DbResult<()> {
    use arara::db::Oracle;
    let db = Oracle::from_env().await?;
    let table = format!("arara_t_{:016x}", rand::random::<u64>());
    let create =
        format!("CREATE TABLE {table} (id NUMBER(10) PRIMARY KEY, nome VARCHAR2(100) NOT NULL)");
    db.transaction(move |c| c.execute(&create, &[])).await?;
    let result = oracle_roundtrip(&db, &table).await;
    db.transaction(move |c| c.execute(&format!("DROP TABLE {table} PURGE"), &[]))
        .await?;
    result
}

#[cfg(feature = "oracle")]
async fn oracle_roundtrip(db: &arara::db::Oracle, table: &str) -> DbResult<()> {
    let insert = format!("INSERT INTO {table} (id, nome) VALUES (:id, :nome)");
    let name = "Arara d'água";
    let insert_one = insert.clone();
    let changed = db
        .transaction(move |c| c.execute_named(&insert_one, &[("nome", &name), ("id", &1i32)]))
        .await?;
    assert_eq!(changed, 1);
    let insert_two = insert.clone();
    let rollback: DbResult<()> = db
        .transaction(move |c| {
            c.execute(&insert_two, &[&2i32, &name])?;
            Err(DbError::Aborted)
        })
        .await;
    assert_eq!(rollback, Err(DbError::Aborted));
    let dup = db
        .transaction(move |c| c.execute(&insert, &[&1i32, &name]))
        .await
        .unwrap_err();
    assert!(matches!(dup, DbError::Oracle { oci: Some(1), .. }));
    let sql = format!("SELECT nome FROM {table}");
    db.read(move |c| {
        assert_eq!(c.query::<String>(&sql, &[])?, [name]);
        assert_eq!(
            c.query_opt::<String>(&format!("{sql} WHERE id = :1"), &[&2i32])?,
            None
        );
        Ok(())
    })
    .await
}
