//! Tipos UUID e JSON do mapeamento até o banco.
use arara_orm::{
    Dialect, Error, Executor, Field, Json, Kind, Model, Outcome, Query, Result, Statement, Uuid,
    Value,
};
use serde_json::json;

#[derive(Model, Clone, Debug)]
#[arara(table = "aorm_documentos4")]
struct Documento {
    id: Uuid,
    grupo_id: Option<Uuid>,
    dados: Option<Json>,
    #[arara(skip)]
    filhos: Vec<Documento>,
}

fn documento(id: u128, pai: Option<u128>, dados: Option<Json>) -> Documento {
    Documento {
        id: Uuid::from_u128(id),
        grupo_id: pai.map(Uuid::from_u128),
        dados,
        filhos: vec![],
    }
}

struct DisplaySql(Dialect);
#[async_trait::async_trait]
impl Executor for DisplaySql {
    fn dialect(&self) -> Dialect {
        self.0
    }
    async fn run(&self, _: Statement) -> Result<Outcome> {
        panic!("SQL inesperado")
    }
}

#[test]
fn json_null_and_sql_null_are_distinct_in_models() -> Result<()> {
    let absent = documento(1, None, None);
    assert!(Documento::from_row(&absent.values())?.filhos.is_empty());
    let explicit = documento(1, None, Some(Json::Null));
    assert_eq!(Documento::COLUMNS[0].kind, Kind::Uuid);
    assert_eq!(Documento::COLUMNS[2].kind, Kind::Json);
    assert_eq!(absent.values()[2], Value::Null(Kind::Json));
    assert_eq!(explicit.values()[2], Value::Json(Json::Null));
    assert_eq!(Documento::from_row(&absent.values())?.dados, None);
    assert_eq!(
        Documento::from_row(&explicit.values())?.dados,
        Some(Json::Null)
    );
    assert!(matches!(
        Uuid::from_value(&Value::Bytes(vec![1; 16])),
        Err(Error::Decode)
    ));
    assert!(matches!(
        Json::from_value(&Value::Null(Kind::Json)),
        Err(Error::Decode)
    ));
    assert!(matches!(
        Json::from_value(&Value::Text("{}".into())),
        Err(Error::Decode)
    ));
    Ok(())
}

#[test]
fn query_keeps_uuid_and_json_values_out_of_sql() -> Result<()> {
    let doc = documento(
        0x0fedcba9_8765_4321_8300_123456789abc,
        None,
        Some(json!({"nome":"D'Água","valor":null})),
    );
    for dialect in [Dialect::Postgres, Dialect::Oracle] {
        let db = DisplaySql(dialect);
        let q = || Query::<Documento>::new(&db);
        let stmt = q().insert_sql(&doc)?;
        assert_eq!(stmt.params, doc.values());
        assert!(!stmt.sql.contains("Água"));
        assert!(!stmt.sql.contains(&doc.id.to_string()));
        let nullable = q().filter("dados", None::<Json>).select_sql()?;
        assert!(nullable.sql.contains("dados IS NULL"));
        assert_eq!(nullable.params.len(), 0);
        let explicit = q().filter("dados", Json::Null).select_sql()?;
        assert!(!explicit.sql.contains("IS NULL"));
        assert_eq!(explicit.params, [Value::Json(Json::Null)]);
        assert!(q().filter("id", doc.id.to_string()).select_sql().is_err());
        assert!(q().filter("dados", "{}").select_sql().is_err());
        assert_eq!(
            q().filter("id", doc.id).select_sql()?.params,
            [Value::Uuid(doc.id)]
        );
    }
    Ok(())
}

#[test]
fn json_primary_keys_are_not_portable() {
    #[derive(Model)]
    #[arara(table = "invalido")]
    struct Invalido {
        id: Json,
    }
    let db = DisplaySql(Dialect::Postgres);
    assert!(Query::<Invalido>::new(&db).select_sql().is_err());
}

#[cfg(any(feature = "postgres", feature = "oracle"))]
mod live {
    use super::*;
    use arara_orm::Database;
    async fn exercise(db: &Database) -> Result<()> {
        assert!(db.auto_migrate::<Documento>().await?.is_empty());
        let q = || db.model::<Documento>();
        let data = json!({"nome":"Açaí d'água 🦜","lista":[true,4.5,null,37]});
        let root_id = 0x0fedcba9_8765_4321_8300_123456789abc;
        let docs = [
            documento(root_id, None, Some(data.clone())),
            documento(2, Some(root_id), Some(Json::Null)),
            documento(3, Some(root_id), None),
            documento(4, Some(root_id), Some(json!(["primeiro", "segundo"]))),
        ];
        let stored = q().create_in_batches(&docs, 2).await?;
        assert_eq!(stored.len(), 4);
        let parent = q()
            .preload_has_many::<Documento>("grupo_id", |d, filhos| d.filhos = filhos)
            .get(docs[0].id)
            .await?
            .ok_or(Error::NotFound)?;
        assert_eq!(parent.id, docs[0].id);
        assert_eq!(parent.dados, Some(data));
        assert_eq!(parent.filhos.len(), 3);
        assert_eq!(parent.filhos[0].dados, Some(Json::Null));
        assert_eq!(parent.filhos[1].dados, None);
        assert_eq!(parent.filhos[2].dados, docs[3].dados);
        assert_eq!(q().filter("dados", None::<Json>).count().await?, 1);
        assert_eq!(q().filter("dados", Json::Null).count().await?, 1);
        assert_eq!(
            q().filter("grupo_id", None::<Uuid>)
                .pluck::<Uuid>("id")
                .await?,
            [parent.id]
        );
        let ids = [docs[1].id, docs[1].id, docs[2].id];
        let next = json!({"eventos":[{"codigo":55}]});
        assert_eq!(
            q().update_in_batches(&ids, &[("dados", Value::from(&next))], 1)
                .await?,
            2
        );
        assert_eq!(
            q().filter("id", docs[2].id).pluck::<Json>("dados").await?,
            [next]
        );
        assert_eq!(q().delete_in_batches(&ids, 2).await?, 2);
        assert_eq!(q().count().await?, 2);
        if db.dialect() == Dialect::Oracle {
            assert!(matches!(
                q().filter("id", parent.id)
                    .update("dados", json!(["x".repeat(4000)]))
                    .await,
                Err(Error::Invalid(_))
            ));
        } else {
            assert_eq!(
                q().filter("id", parent.id)
                    .update("dados", json!(true))
                    .await?,
                1
            );
            assert_eq!(q().get(parent.id).await?.unwrap().dados, Some(json!(true)));
        }
        Ok(())
    }

    async fn run(db: Database) -> Result<()> {
        assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
        let plan = db.plan_migration::<Documento>().await?;
        assert!(matches!(plan.statements.as_slice(),[s] if s.starts_with("CREATE TABLE ")));
        assert_eq!(db.auto_migrate::<Documento>().await?, plan);
        let copy = db.clone();
        let result = tokio::spawn(async move { exercise(&copy).await }).await;
        db.run(Statement::new(
            "DROP TABLE aorm_documentos4".to_owned(),
            vec![],
            vec![],
        ))
        .await?;
        result.unwrap()
    }
    #[cfg(feature = "postgres")]
    #[tokio::test]
    #[ignore = "requer PostgreSQL descartável com DDL e ARARA_ORM_TEST=1"]
    async fn postgres_uuid_json() -> Result<()> {
        run(Database::from_postgres(
            arara_orm::db::Postgres::from_env().await?,
        ))
        .await
    }
    #[cfg(feature = "oracle")]
    #[tokio::test]
    #[ignore = "requer Oracle com DDL, Oracle Client e ARARA_ORM_TEST=1"]
    async fn oracle_uuid_json() -> Result<()> {
        run(Database::from_oracle(
            arara_orm::db::Oracle::from_env().await?,
        ))
        .await
    }
}
