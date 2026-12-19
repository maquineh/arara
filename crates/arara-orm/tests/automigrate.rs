//! Use apenas em um esquema exclusivo de teste com permissão de DDL.
#![cfg(any(feature = "postgres", feature = "oracle"))]

use arara_orm::{
    Database, Decimal, Dialect, Error, Executor, Model, NaiveDateTime, Result, Statement,
};

#[derive(Model)]
#[arara(table = "aorm_auto3")]
struct Cadastro {
    #[arara(generated)]
    id: i64,
    #[arara(column = "nome")]
    descricao: String,
    ativo: bool,
    ano: i32,
    latitude: f64,
    valor: Decimal,
    imagem: Vec<u8>,
}

#[derive(Model)]
#[arara(table = "aorm_auto3")]
struct Evolucao {
    #[arara(generated)]
    id: i64,
    nome: String,
    nota: Option<String>,
    #[arara(soft_delete)]
    removido_em: Option<NaiveDateTime>,
}

#[derive(Model)]
#[arara(table = "aorm_auto3")]
struct Incompativel {
    #[arara(generated)]
    id: i64,
    apelido: Option<String>,
    nome: i32,
}

async fn exercise(db: Database) -> Result<()> {
    let before = db.plan_migration::<Cadastro>().await?;
    // Um esquema reutilizado faz o teste parar antes de qualquer alteração.
    assert!(matches!(before.statements.as_slice(), [s] if s.starts_with("CREATE TABLE ")));
    assert_eq!(db.plan_migration::<Cadastro>().await?, before);
    assert_eq!(db.auto_migrate::<Cadastro>().await?, before);
    assert!(db.auto_migrate::<Cadastro>().await?.is_empty());
    let item = db
        .model::<Cadastro>()
        .create(&Cadastro {
            id: 0,
            descricao: "Açaí".into(),
            ativo: true,
            ano: 2026,
            latitude: -3.125,
            valor: Decimal::new(1250, 2),
            imagem: vec![0, 1, 2],
        })
        .await?;
    let additions = db.plan_migration::<Evolucao>().await?;
    assert!(matches!(additions.statements.as_slice(), [s] if s.starts_with("ALTER TABLE ")));
    if db.dialect() == Dialect::Postgres {
        let (left, right) =
            tokio::join!(db.auto_migrate::<Evolucao>(), db.auto_migrate::<Evolucao>());
        let mut applied = left?.statements;
        applied.extend(right?.statements);
        assert_eq!(applied, additions.statements);
    } else {
        assert_eq!(db.auto_migrate::<Evolucao>().await?, additions);
    }
    assert!(db.auto_migrate::<Evolucao>().await?.is_empty());
    assert!(db.plan_migration::<Cadastro>().await?.is_empty());
    let migrated = db.model::<Evolucao>().get(item.id).await?.unwrap();
    assert_eq!(migrated.nome, "Açaí");
    assert!(migrated.nota.is_none() && migrated.removido_em.is_none());
    assert!(matches!(
        db.auto_migrate::<Incompativel>().await,
        Err(Error::Migration(_))
    ));
    let old = db.model::<Cadastro>().get(item.id).await?.unwrap();
    assert_eq!(old.descricao, item.descricao);
    assert_eq!(old.valor, item.valor);
    assert_eq!(old.imagem, item.imagem);
    db.run(Statement::new("DROP TABLE aorm_auto3", vec![], vec![]))
        .await?;
    Ok(())
}

fn require_scratch() {
    assert_eq!(
        std::env::var("ARARA_ORM_TEST").as_deref(),
        Ok("1"),
        "Use um esquema descartável exclusivo"
    );
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "exige PostgreSQL descartável, permissão de DDL e ARARA_ORM_TEST=1"]
async fn postgres_automigrate() -> Result<()> {
    require_scratch();
    exercise(Database::from_postgres(
        arara_db::Postgres::from_env().await?,
    ))
    .await
}

#[cfg(feature = "oracle")]
#[tokio::test]
#[ignore = "exige Oracle descartável, quota, Oracle Client e ARARA_ORM_TEST=1"]
async fn oracle_automigrate() -> Result<()> {
    require_scratch();
    exercise(Database::from_oracle(arara_db::Oracle::from_env().await?)).await
}
