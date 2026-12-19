use arara_orm::{
    Dialect, Executor, Model, NaiveDateTime, Outcome, Query, Result, Statement, Value,
};
use std::sync::Mutex;

#[derive(Clone, Model)]
#[arara(table = "aorm_pag4")]
struct Item {
    id: i64,
    nome: String,
    pai_id: Option<i64>,
    #[arara(soft_delete)]
    removido: Option<NaiveDateTime>,
    #[arara(skip)]
    filhos: Vec<Item>,
}
fn item(id: i64, nome: &str) -> Item {
    Item {
        id,
        nome: nome.into(),
        pai_id: (id > 1).then_some(1),
        removido: None,
        filhos: Vec::new(),
    }
}

#[derive(Model)]
#[arara(table = "outra.aorm_pag4")]
struct Fixo {
    id: i64,
}

struct Recorder(Dialect, &'static str, Mutex<Vec<Statement>>);
#[async_trait::async_trait]
impl Executor for Recorder {
    fn dialect(&self) -> Dialect {
        self.0
    }
    fn schema_name(&self) -> Option<&str> {
        Some(self.1)
    }
    async fn run(&self, stmt: Statement) -> Result<Outcome> {
        let rows = if stmt.sql.starts_with("SELECT COUNT") {
            vec![vec![Value::I64(3)]]
        } else {
            vec![item(3, "teste").values()]
        };
        self.2.lock().unwrap().push(stmt);
        Ok(Outcome { affected: 1, rows })
    }
}

#[tokio::test]
async fn page_shape_scope_and_boundaries() -> Result<()> {
    for dialect in [Dialect::Oracle, Dialect::Postgres] {
        let db = Recorder(dialect, "loja_a", Mutex::new(vec![]));
        let q = || Query::<Item>::new(&db).filter("nome", "teste");
        assert!(q().paginate(0, 5).await.is_err());
        assert!(q().paginate(1, 0).await.is_err());
        assert!(q().paginate(1, 1001).await.is_err());
        assert!(q().paginate(u64::MAX, 100).await.is_err());
        assert!(q().for_update().paginate(1, 10).await.is_err());
        assert!(q().offset(8).paginate(1, 10).await.is_err());
        assert!(db.2.lock().unwrap().is_empty());
        let page = q().order_by("nome").paginate(2, 2).await?;
        assert_eq!(
            (page.page, page.total, page.total_pages, page.items.len()),
            (2, 3, 2, 1)
        );
        assert!(page.has_previous() && !page.has_next());
        assert!(page.items[0].filhos.is_empty());
        let stmts = std::mem::take(&mut *db.2.lock().unwrap());
        assert_eq!(stmts.len(), 2);
        assert!(
            stmts[0]
                .sql
                .starts_with("SELECT COUNT(*) FROM loja_a.aorm_pag4 WHERE removido IS NULL")
        );
        assert_eq!(stmts[0].params, ["teste".into()]);
        assert!(stmts[1].sql.contains("ORDER BY nome ASC, id ASC"));
        assert!(stmts[1].sql.ends_with(match dialect {
            Dialect::Oracle => " OFFSET :2 ROWS FETCH NEXT :3 ROWS ONLY",
            Dialect::Postgres => " LIMIT $2 OFFSET $3",
        }));
        assert_eq!(
            stmts[1].params,
            ["teste".into(), Value::I64(2), Value::I64(2)]
        );
        assert!(q().paginate(9, 2).await?.items.is_empty());
        assert_eq!(db.2.lock().unwrap().len(), 1);
    }
    Ok(())
}

#[test]
fn schema_writes_stay_qualified_and_invalid_scopes_fail() -> Result<()> {
    for dialect in [Dialect::Oracle, Dialect::Postgres] {
        let db = Recorder(dialect, "filial", Mutex::new(vec![]));
        let q = || Query::<Item>::new(&db);
        assert!(
            q().insert_sql(&item(1, "a"))?
                .sql
                .starts_with("INSERT INTO filial.aorm_pag4 ")
        );
        for stmt in [
            q().filter("id", 1).delete_sql()?,
            q().filter("id", 1).force_delete_sql()?,
            q().filter("id", 1).restore_sql()?,
            q().filter("id", 1).update_sql(&[("nome", "novo".into())])?,
        ] {
            assert!(stmt.sql.contains(" filial.aorm_pag4 "));
        }
        assert!(Query::<Fixo>::new(&db).select_sql().is_err());
        for name in ["a.b", "a;DROP", "", "a\"b", "x--", "/"] {
            let invalid = Recorder(dialect, name, Mutex::new(vec![]));
            assert!(Query::<Item>::new(&invalid).select_sql().is_err());
        }
    }
    Ok(())
}

#[cfg(any(feature = "postgres", feature = "oracle"))]
mod live {
    use super::*;
    use arara_orm::{Database, Error, Schema};
    async fn execute(db: &Database, sql: &str) -> Result<()> {
        db.run(Statement::new(sql.to_string(), vec![], vec![]))
            .await?;
        Ok(())
    }
    async fn exercise(scope: &Schema) -> Result<()> {
        let q = || scope.model::<Item>();
        assert_eq!(q().paginate(1, 10).await?.total_pages, 0);
        q().create_in_batches(&[item(1, "A"), item(2, "B"), item(3, "C")], 2)
            .await?;
        let page = q()
            .order_by("id")
            .preload_has_many::<Item>("pai_id", |p, f| p.filhos = f)
            .paginate(1, 1)
            .await?;
        assert_eq!(page.items[0].filhos.len(), 2);
        assert!(page.has_next() && !page.has_previous());
        let joined = q()
            .inner_join::<Item>("pai_id", "id")
            .order_by("t0.id")
            .paginate(2, 1)
            .await?;
        assert_eq!((joined.total, joined.items[0].id), (2, 3));
        let sub = q()
            .filter_in_subquery("pai_id", "id", q().filter("nome", "A"))
            .paginate(1, 1)
            .await?;
        assert_eq!((sub.total, sub.items[0].id), (2, 2));
        scope
            .transaction(async |tx| {
                assert_eq!(tx.schema_name(), Some(scope.name()));
                let bad: Result<()> = tx
                    .savepoint(async |sp| {
                        assert_eq!(sp.schema_name(), Some(scope.name()));
                        sp.model::<Item>().filter("id", 1).delete().await?;
                        Err(Error::Invalid("desfazer exclusão"))
                    })
                    .await;
                assert!(matches!(bad, Err(Error::Invalid("desfazer exclusão"))));
                assert_eq!(tx.model::<Item>().count().await?, 3);
                tx.model::<Item>().filter("id", 2).delete().await?;
                Ok(())
            })
            .await?;
        let last = q().paginate(2, 1).await?;
        assert_eq!((last.total, last.items[0].id), (2, 3));
        assert_eq!(q().only_deleted().count().await?, 1);
        Ok(())
    }

    #[cfg(feature = "postgres")]
    #[tokio::test]
    #[ignore = "PostgreSQL de teste com permissão para criar schemas e ARARA_ORM_TEST=1"]
    async fn postgres_schema_page() -> Result<()> {
        assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
        let db = Database::from_postgres(arara_orm::db::Postgres::from_env().await?);
        for schema in ["aorm_tenant_a4", "aorm_tenant_b4"] {
            execute(&db, &format!("CREATE SCHEMA {schema}")).await?;
            execute(&db,&format!("CREATE TABLE {schema}.aorm_pag4 (id BIGINT PRIMARY KEY, nome TEXT NOT NULL, pai_id BIGINT, removido TIMESTAMP(6))")).await?;
        }
        let a = db.schema("aorm_tenant_a4")?;
        let b = db.schema("aorm_tenant_b4")?;
        b.model::<Item>().create(&item(1, "Outro")).await?;
        exercise(&a).await?;
        assert_eq!(b.model::<Item>().get(1).await?.unwrap().nome, "Outro");
        assert_eq!(b.model::<Item>().count().await?, 1);
        assert!(
            a.model::<Item>()
                .filter_in_subquery("id", "id", b.model::<Item>())
                .select_sql()
                .is_err()
        );
        for schema in [a.name(), b.name()] {
            execute(&db, &format!("DROP TABLE {schema}.aorm_pag4")).await?;
            execute(&db, &format!("DROP SCHEMA {schema}")).await?;
        }
        Ok(())
    }

    #[cfg(feature = "oracle")]
    #[tokio::test]
    #[ignore = "Oracle Client e schema Oracle exclusivo para DDL com ARARA_ORM_TEST=1"]
    async fn oracle_schema_page() -> Result<()> {
        assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
        let db = Database::from_oracle(arara_orm::db::Oracle::from_env().await?);
        let schema = std::env::var("ARARA_ORACLE_USER").unwrap();
        let scope = db.schema(&schema)?;
        let name = format!("{}.aorm_pag4", scope.name());
        execute(&db,&format!("CREATE TABLE {name} (id NUMBER(19) PRIMARY KEY, nome VARCHAR2(80 CHAR) NOT NULL, pai_id NUMBER(19), removido TIMESTAMP(6))")).await?;
        let result = exercise(&scope).await;
        execute(&db, &format!("DROP TABLE {name}")).await?;
        result
    }
}
