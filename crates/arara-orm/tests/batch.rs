use arara_orm::{
    Dialect, Executor, Model, NaiveDateTime, Outcome, Query, Result, Statement, Value,
};
use std::sync::Mutex;

#[derive(Debug, PartialEq, Model)]
#[arara(table = "aorm_lote")]
struct Item {
    id: i64,
    nome: String,
}

fn item(id: i64) -> Item {
    Item {
        id,
        nome: format!("D'água {id}"),
    }
}

#[derive(Debug, PartialEq, Model)]
#[arara(table = "aorm_lote_auto")]
struct Auto {
    #[arara(generated)]
    id: i64,
    nome: String,
    #[arara(soft_delete)]
    removido: Option<NaiveDateTime>,
}

fn auto(nome: &str) -> Auto {
    Auto {
        id: 0,
        nome: nome.into(),
        removido: None,
    }
}

#[derive(Model)]
#[arara(table = "aorm_lote", hooks)]
struct Validado {
    id: i64,
    nome: String,
}
impl arara_orm::Hooks for Validado {
    fn before_create(&mut self) -> Result<()> {
        self.nome = self.nome.trim().to_owned();
        Ok(())
    }
    fn after_create(&self) -> Result<()> {
        if self.nome == "bloqueado" {
            return Err(arara_orm::Error::Invalid("cancelado por hook"));
        }
        Ok(())
    }
}

fn validado(id: i64, nome: &str) -> Validado {
    Validado {
        id,
        nome: nome.into(),
    }
}

// Captura as instruções de uma transação sem usar drivers externos.
struct Log(Dialect, Mutex<Vec<Statement>>);

impl Log {
    fn new(dialect: Dialect) -> Self {
        Self(dialect, Mutex::new(Vec::new()))
    }
    fn take(&self) -> Vec<Statement> {
        std::mem::take(&mut *self.1.lock().unwrap())
    }
}

#[async_trait::async_trait]
impl Executor for Log {
    fn dialect(&self) -> Dialect {
        self.0
    }
    fn in_transaction(&self) -> bool {
        true
    }
    async fn run(&self, stmt: Statement) -> Result<Outcome> {
        let mut log = self.1.lock().unwrap();
        let (affected, rows) = if stmt.returning {
            (1, vec![vec![Value::I64(log.len() as i64 + 10)]])
        } else if stmt.sql.starts_with("INSERT") {
            ((stmt.params.len() / Item::COLUMNS.len()) as u64, vec![])
        } else if stmt.sql.contains(" IN (") {
            (
                stmt.params.len() as u64 - u64::from(stmt.sql.contains("SET nome =")),
                vec![],
            )
        } else {
            (1, vec![])
        };
        log.push(stmt);
        Ok(Outcome { affected, rows })
    }
}

#[tokio::test]
async fn multi_insert_uses_bound_values_and_restarts_bind_positions() -> Result<()> {
    for (dialect, expected) in [
        (
            Dialect::Postgres,
            "INSERT INTO aorm_lote (id, nome) VALUES ($1, $2), ($3, $4)",
        ),
        (
            Dialect::Oracle,
            "INSERT ALL INTO aorm_lote (id, nome) VALUES (:1, :2) INTO aorm_lote (id, nome) VALUES (:3, :4) SELECT 1 FROM DUAL",
        ),
    ] {
        let db = Log::new(dialect);
        let items = [item(7), item(3), item(1), item(9)];
        let inserted = Query::new(&db).create_in_batches(&items, 2).await?;
        assert_eq!(inserted, items);
        let log = db.take();
        assert_eq!(log.len(), 2);
        for (stmt, chunk) in log.iter().zip(items.chunks(2)) {
            assert_eq!(stmt.sql, expected);
            assert_eq!(
                stmt.params,
                chunk.iter().flat_map(Model::values).collect::<Vec<_>>()
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn generated_keys_follow_the_input_and_delete_uses_the_model_scope() -> Result<()> {
    for dialect in [Dialect::Postgres, Dialect::Oracle] {
        let db = Log::new(dialect);
        let rows = Query::new(&db)
            .create_in_batches(&[auto("b"), auto("a")], 2)
            .await?;
        assert_eq!((rows[0].id, rows[0].nome.as_str()), (10, "b"));
        assert_eq!((rows[1].id, rows[1].nome.as_str()), (11, "a"));
        assert!(db.take().iter().all(|s| s.returning));
        let affected = Query::<Auto>::new(&db)
            .delete_in_batches(&[10, 11], 1)
            .await?;
        assert_eq!(affected, 2);
        let log = db.take();
        assert_eq!(log.len(), 2);
        assert!(log.iter().all(
            |s| s.sql.starts_with("UPDATE aorm_lote_auto SET removido = ")
                && s.sql.contains("removido IS NULL")
        ));
    }
    Ok(())
}

#[tokio::test]
async fn update_and_delete_deduplicate_and_cap_each_in_predicate() -> Result<()> {
    let db = Log::new(Dialect::Oracle);
    let ids = [Value::I32(9), Value::I64(2), Value::I32(7), Value::I64(9)];
    let changes = [("nome", Value::from("revisado"))];
    let affected = Query::<Item>::new(&db)
        .update_in_batches(&ids, &changes, 2)
        .await?;
    assert_eq!(affected, 3);
    let log = db.take();
    assert_eq!(log.len(), 2);
    assert_eq!(
        log[0].sql,
        "UPDATE aorm_lote SET nome = :1 WHERE id IN (:2, :3)"
    );
    assert_eq!(
        log[0].params,
        [Value::from("revisado"), Value::I64(9), Value::I64(2)]
    );
    assert_eq!(log[1].params, [Value::from("revisado"), Value::I64(7)]);
    let ids: Vec<_> = (0..2001).collect();
    let n = Query::<Item>::new(&db)
        .delete_in_batches(&ids, usize::MAX)
        .await?;
    assert_eq!(n, 2001);
    let log = db.take();
    assert_eq!(
        log.iter().map(|s| s.params.len()).collect::<Vec<_>>(),
        [1000, 1000, 1]
    );
    assert_eq!(log[2].sql, "DELETE FROM aorm_lote WHERE id IN (:1)");
    Ok(())
}

#[tokio::test]
async fn hooks_transform_each_model_and_stop_after_first_failure() -> Result<()> {
    let db = Log::new(Dialect::Postgres);
    let rows = [
        validado(1, "  café "),
        validado(2, "bloqueado"),
        validado(3, "omitido"),
    ];
    let result = Query::new(&db).create_in_batches(&rows, 3).await;
    assert!(matches!(
        result,
        Err(arara_orm::Error::Invalid("cancelado por hook"))
    ));
    let log = db.take();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0].params[1], Value::from("café"));
    assert_eq!(log[1].params[1], Value::from("bloqueado"));
    Ok(())
}

#[tokio::test]
async fn oracle_keeps_a_bound_on_total_insert_columns() -> Result<()> {
    let db = Log::new(Dialect::Oracle);
    let items = (1..=451).map(item).collect::<Vec<_>>();
    Query::new(&db)
        .create_in_batches(&items, usize::MAX)
        .await?;
    let log = db.take();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0].params.len(), 900);
    assert_eq!(log[1].params.len(), 2);
    Ok(())
}

#[tokio::test]
async fn empty_is_a_noop_and_invalid_input_never_broadens_the_write() -> Result<()> {
    let db = Log::new(Dialect::Postgres);
    let q = || Query::<Item>::new(&db);
    assert!(q().create_in_batches(&[], 1).await?.is_empty());
    assert_eq!(q().save_in_batches(&[], 1).await?, 0);
    assert_eq!(q().delete_in_batches::<i64>(&[], 1).await?, 0);
    assert_eq!(q().update_in_batches::<i64>(&[], &[], 1).await?, 0);
    assert!(q().create_in_batches(&[], 0).await.is_err());
    assert!(
        q().filter("id", 4)
            .save_in_batches(&[item(3)], 1)
            .await
            .is_err()
    );
    assert!(q().allow_all().delete_in_batches(&[3], 1).await.is_err());
    assert!(q().limit(1).delete_in_batches(&[3], 1).await.is_err());
    assert!(
        Query::<Auto>::new(&db)
            .with_deleted()
            .delete_in_batches(&[3], 1)
            .await
            .is_err()
    );
    assert!(
        Query::<Auto>::new(&db)
            .only_deleted()
            .delete_in_batches(&[3], 1)
            .await
            .is_err()
    );
    assert!(q().delete_in_batches(&[Some(3), None], 1).await.is_err());
    assert!(
        q().update_in_batches(&[3], &[("id", 8.into())], 2)
            .await
            .is_err()
    );
    assert!(q().update_in_batches(&[3], &[], 1).await.is_err());
    assert!(db.take().is_empty());
    Ok(())
}

#[cfg(any(feature = "postgres", feature = "oracle"))]
mod live {
    use super::*;
    use arara_orm::{
        Database, Error,
        migration::{Migration, Migrator, State},
    };

    async fn exercise(db: &Database) -> Result<()> {
        // O último grupo falha depois do primeiro INSERT com duas linhas.
        let duplicate = [item(1), item(2), item(1)];
        assert!(
            db.model::<Item>()
                .create_in_batches(&duplicate, 2)
                .await
                .is_err()
        );
        assert_eq!(db.model::<Item>().count().await?, 0);
        let mut rows = db
            .model::<Item>()
            .create_in_batches(&[item(1), item(2), item(3)], 2)
            .await?;
        assert_eq!(rows, [item(1), item(2), item(3)]);
        rows[1].nome = "alterado".into();
        let tx = db.begin().await?;
        assert_eq!(tx.model::<Item>().save_in_batches(&rows, 2).await?, 3);
        assert_eq!(tx.model::<Item>().get(2).await?.unwrap().nome, "alterado");
        tx.rollback().await?;
        assert_eq!(db.model::<Item>().get(2).await?, Some(item(2)));
        let n = db
            .model::<Item>()
            .update_in_batches(&[1, 2, 2, 3], &[("nome", "novo".into())], 2)
            .await?;
        assert_eq!(n, 3);
        assert_eq!(db.model::<Item>().filter("nome", "novo").count().await?, 3);
        assert_eq!(
            db.model::<Item>()
                .delete_in_batches(&[1, 2, 3, 4], 2)
                .await?,
            3
        );
        assert_eq!(db.model::<Item>().count().await?, 0);

        let tx = db.begin().await?;
        assert!(
            tx.model::<Item>()
                .create_in_batches(&duplicate, 2)
                .await
                .is_err()
        );
        assert!(matches!(tx.commit().await, Err(Error::RollbackOnly)));
        assert_eq!(db.model::<Item>().count().await?, 0);
        // Um callback pode falhar depois de o banco aceitar a linha.
        let rows = [validado(4, "vigente"), validado(5, "bloqueado")];
        assert!(matches!(
            db.model::<Validado>().create_in_batches(&rows, 2).await,
            Err(Error::Invalid("cancelado por hook"))
        ));
        assert_eq!(db.model::<Item>().count().await?, 0);
        let tx = db.begin().await?;
        tx.model::<Item>().create(&item(6)).await?;
        assert!(
            tx.model::<Validado>()
                .create_in_batches(&rows, 2)
                .await
                .is_err()
        );
        assert!(matches!(tx.commit().await, Err(Error::RollbackOnly)));
        assert_eq!(db.model::<Item>().count().await?, 0);
        let autos = db
            .model::<Auto>()
            .create_in_batches(&[auto("um"), auto("dois")], 2)
            .await?;
        assert_ne!(autos[0].id, autos[1].id);
        assert_eq!(
            db.model::<Auto>().get(autos[1].id).await?.unwrap().nome,
            "dois"
        );
        let ids = autos.iter().map(|m| m.id).collect::<Vec<_>>();
        assert_eq!(db.model::<Auto>().delete_in_batches(&ids, 2).await?, 2);
        assert_eq!(db.model::<Auto>().delete_in_batches(&ids, 2).await?, 0);
        assert_eq!(db.model::<Auto>().count().await?, 0);
        Ok(())
    }

    async fn exercise_schema(db: Database) -> Result<()> {
        assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
        let up: &[&str] = match db.dialect() {
            Dialect::Postgres => &[
                "CREATE TABLE aorm_lote (id BIGINT PRIMARY KEY, nome VARCHAR(80) NOT NULL)",
                "CREATE TABLE aorm_lote_auto (id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, nome VARCHAR(80) NOT NULL, removido TIMESTAMP(6))",
            ],
            Dialect::Oracle => &[
                "CREATE TABLE aorm_lote (id NUMBER(19) PRIMARY KEY, nome VARCHAR2(80 CHAR) NOT NULL)",
                "CREATE TABLE aorm_lote_auto (id NUMBER(19) GENERATED ALWAYS AS IDENTITY PRIMARY KEY, nome VARCHAR2(80 CHAR) NOT NULL, removido TIMESTAMP(6))",
            ],
        };
        let plan = [Migration::new(
            1,
            "lote",
            up,
            &["DROP TABLE aorm_lote_auto", "DROP TABLE aorm_lote"],
        )];
        let m = Migrator::new(&plan)?.with_history("aorm_lote_migrations")?;
        assert_eq!(m.status(&db).await?[0].state, State::Pending);
        assert_eq!(m.up(&db).await?, [1]);
        let result = exercise(&db).await;
        assert_eq!(m.down(&db, 1).await?, [1]);
        result
    }

    #[cfg(feature = "postgres")]
    #[tokio::test]
    #[ignore = "exige PostgreSQL descartável e ARARA_ORM_TEST=1"]
    async fn postgres_batch() -> Result<()> {
        exercise_schema(Database::from_postgres(
            arara_db::Postgres::from_env().await?,
        ))
        .await
    }

    #[cfg(feature = "oracle")]
    #[tokio::test]
    #[ignore = "exige Oracle descartável com Oracle Client e ARARA_ORM_TEST=1"]
    async fn oracle_batch() -> Result<()> {
        exercise_schema(Database::from_oracle(arara_db::Oracle::from_env().await?)).await
    }
}
