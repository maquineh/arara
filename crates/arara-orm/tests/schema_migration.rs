#![cfg(feature = "postgres")]

use arara_orm::{Database, Error, Executor, Model, Result, Statement};

#[derive(Model)]
#[arara(table = "aorm_escopo6")]
struct Original {
    #[arara(generated)]
    id: i64,
    nome: String,
}

#[derive(Model)]
#[arara(table = "aorm_escopo6")]
struct Estendido {
    #[arara(generated)]
    id: i64,
    nome: String,
    apelido: Option<String>,
}

#[derive(Model)]
#[arara(table = "aorm_filial_b6.aorm_escopo6")]
struct Qualificado {
    id: i64,
}

async fn execute(db: &Database, sql: String) -> Result<()> {
    db.run(Statement::new(sql, vec![], vec![])).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "PostgreSQL descartável com DDL em dois schemas e ARARA_ORM_TEST=1"]
async fn postgres_schema_migration_isolates_ddl() -> Result<()> {
    assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
    let db = Database::from_postgres(arara_orm::db::Postgres::from_env().await?);
    let a = db.schema("aorm_filial_a6")?;
    let b = db.schema("aorm_filial_b6")?;
    // O schema padrão deve continuar sem essa tabela ao final do teste.
    let default_plan = db.plan_migration::<Original>().await?;
    assert!(default_plan.statements[0].starts_with("CREATE TABLE aorm_escopo6 ("));
    for scope in [&a, &b] {
        execute(&db, format!("CREATE SCHEMA {}", scope.name())).await?;
        let preview = scope.plan_migration::<Original>().await?;
        assert_eq!(preview.table, Original::TABLE);
        assert!(
            preview.statements[0]
                .starts_with(&format!("CREATE TABLE {}.aorm_escopo6 (", scope.name()))
        );
        assert_eq!(preview, scope.auto_migrate::<Original>().await?);
        assert!(scope.auto_migrate::<Original>().await?.is_empty());
        let saved = scope
            .model::<Original>()
            .create(&Original {
                id: 0,
                nome: scope.name().into(),
            })
            .await?;
        assert_eq!(saved.id, 1);
    }
    assert!(matches!(
        a.auto_migrate::<Qualificado>().await,
        Err(Error::Invalid(_))
    ));
    let applied = a.auto_migrate::<Estendido>().await?;
    assert_eq!(
        applied.statements,
        ["ALTER TABLE aorm_filial_a6.aorm_escopo6 ADD COLUMN apelido TEXT"]
    );
    assert!(a.plan_migration::<Estendido>().await?.is_empty());
    let saved = a.model::<Estendido>().get(1).await?.unwrap();
    assert_eq!(saved.nome, a.name());
    assert!(saved.apelido.is_none());
    assert_eq!(b.model::<Original>().get(1).await?.unwrap().nome, b.name());
    assert_eq!(
        b.plan_migration::<Estendido>().await?.statements,
        ["ALTER TABLE aorm_filial_b6.aorm_escopo6 ADD COLUMN apelido TEXT"]
    );
    assert_eq!(default_plan, db.plan_migration::<Original>().await?);
    for scope in [&a, &b] {
        execute(&db, format!("DROP TABLE {}.aorm_escopo6", scope.name())).await?;
        execute(&db, format!("DROP SCHEMA {}", scope.name())).await?;
    }
    Ok(())
}
