//! Use somente num esquema descartável. O mesmo contrato é usado nos dois drivers.
#![cfg(any(feature = "postgres", feature = "oracle"))]
use arara_orm::{
    Database, Decimal, Dialect, Error, Executor, Model, NaiveDateTime, Op, Result, Value,
    migration::{Migration, Migrator, State},
    relation::{attach, detach},
};

#[derive(Model, Clone, Debug, PartialEq)]
#[arara(table = "aorm_pais")]
struct Pai {
    id: i64,
    nome: String,
    #[arara(skip)]
    perfil: Option<Perfil>,
    #[arara(skip)]
    filhos: Vec<Filho>,
    #[arara(skip)]
    grupos: Vec<Grupo>,
}
#[derive(Model, Clone, Debug, PartialEq)]
#[arara(table = "aorm_perfis")]
struct Perfil {
    id: i64,
    pai_id: i64,
}
#[derive(Model, Clone, Debug, PartialEq)]
#[arara(table = "aorm_filhos")]
struct Filho {
    #[arara(generated)]
    id: i64,
    pai_id: i64,
    nome: String,
    preco: Decimal,
    nota: Option<String>,
    marcado: bool,
    instante: NaiveDateTime,
    #[arara(skip)]
    pai: Option<PaiResumo>,
}
// Modelo parcial sobre a mesma tabela. Permite carregar a direção inversa
// sem exigir uma estrutura recursiva ou trazer todas as colunas.
#[derive(Model, Clone, Debug, PartialEq)]
#[arara(table = "aorm_pais")]
struct PaiResumo {
    id: i64,
    nome: String,
}
#[derive(Model, Clone, Debug, PartialEq)]
#[arara(table = "aorm_grupos")]
struct Grupo {
    id: i64,
}
#[derive(Model, Clone)]
#[arara(table = "aorm_vinculos")]
struct Vinculo {
    id: i64,
    pai_id: i64,
    grupo_id: i64,
}

fn plan(dialect: Dialect) -> [Migration<'static>; 1] {
    let up: &[&str] = match dialect {
        Dialect::Postgres => &[
            "CREATE TABLE aorm_pais (id BIGINT PRIMARY KEY, nome VARCHAR(100) NOT NULL)",
            "CREATE TABLE aorm_perfis (id BIGINT PRIMARY KEY, pai_id BIGINT NOT NULL UNIQUE REFERENCES aorm_pais(id))",
            "CREATE TABLE aorm_filhos (id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, pai_id BIGINT NOT NULL REFERENCES aorm_pais(id), nome VARCHAR(100) NOT NULL, preco NUMERIC(24,6) NOT NULL, nota VARCHAR(50), marcado BOOLEAN NOT NULL, instante TIMESTAMP(6) NOT NULL)",
            "CREATE TABLE aorm_grupos (id BIGINT PRIMARY KEY)",
            "CREATE TABLE aorm_vinculos (id BIGINT PRIMARY KEY, pai_id BIGINT NOT NULL REFERENCES aorm_pais(id), grupo_id BIGINT NOT NULL REFERENCES aorm_grupos(id), UNIQUE(pai_id,grupo_id))",
        ],
        Dialect::Oracle => &[
            "CREATE TABLE aorm_pais (id NUMBER(19) PRIMARY KEY, nome VARCHAR2(100 CHAR) NOT NULL)",
            "CREATE TABLE aorm_perfis (id NUMBER(19) PRIMARY KEY, pai_id NUMBER(19) NOT NULL UNIQUE REFERENCES aorm_pais(id))",
            "CREATE TABLE aorm_filhos (id NUMBER(19) GENERATED ALWAYS AS IDENTITY PRIMARY KEY, pai_id NUMBER(19) NOT NULL REFERENCES aorm_pais(id), nome VARCHAR2(100 CHAR) NOT NULL, preco NUMBER(24,6) NOT NULL, nota VARCHAR2(50 CHAR), marcado NUMBER(1) NOT NULL, instante TIMESTAMP(6) NOT NULL)",
            "CREATE TABLE aorm_grupos (id NUMBER(19) PRIMARY KEY)",
            "CREATE TABLE aorm_vinculos (id NUMBER(19) PRIMARY KEY, pai_id NUMBER(19) NOT NULL REFERENCES aorm_pais(id), grupo_id NUMBER(19) NOT NULL REFERENCES aorm_grupos(id), UNIQUE(pai_id,grupo_id))",
        ],
    };
    [Migration::new(
        1,
        "contrato",
        up,
        &[
            "DROP TABLE aorm_vinculos",
            "DROP TABLE aorm_grupos",
            "DROP TABLE aorm_filhos",
            "DROP TABLE aorm_perfis",
            "DROP TABLE aorm_pais",
        ],
    )]
}

async fn exercise(db: &Database) -> Result<()> {
    let parent = Pai {
        id: 11,
        nome: "Manaus".into(),
        perfil: None,
        filhos: vec![],
        grupos: vec![],
    };
    let child = Filho {
        id: 0,
        pai_id: 11,
        nome: "Arara d'água".into(),
        preco: Decimal::from_str_exact("9007199254740993.123456").unwrap(),
        nota: None,
        marcado: true,
        instante: NaiveDateTime::parse_from_str(
            "2026-01-15 12:15:09.123456",
            "%Y-%m-%d %H:%M:%S%.f",
        )
        .unwrap(),
        pai: None,
    };
    let (a, b) = db
        .transaction(async |tx| {
            tx.model::<Pai>().create(&parent).await?;
            tx.model::<Perfil>()
                .create(&Perfil {
                    id: 120,
                    pai_id: 11,
                })
                .await?;
            tx.model::<Grupo>().create(&Grupo { id: 43 }).await?;
            attach(
                tx,
                &Vinculo {
                    id: 7,
                    pai_id: 11,
                    grupo_id: 43,
                },
            )
            .await?;
            let a = tx.model::<Filho>().create(&child).await?;
            let b = tx.model::<Filho>().create(&child).await?;
            Ok((a, b))
        })
        .await?;
    assert!(b.id > a.id && a.id > 0);
    assert_eq!(db.model::<Filho>().get(a.id).await?, Some(a.clone()));
    assert_eq!(
        db.model::<Filho>()
            .filter("nota", None::<String>)
            .count()
            .await?,
        2
    );
    let names = db
        .model::<Filho>()
        .filter_op("nome", Op::Like, "Arara%")
        .order_by("nome")
        .offset(1)
        .limit(1)
        .pluck::<i64>("id")
        .await?;
    assert_eq!(names, [b.id]);
    let p = db
        .model::<Pai>()
        .preload_has_one::<Perfil>("pai_id", |p, v| p.perfil = v)
        .preload_has_many::<Filho>("pai_id", |p, v| p.filhos = v)
        .preload_many_to_many::<Vinculo, Grupo>("pai_id", "grupo_id", |p, v| p.grupos = v)
        .first()
        .await?
        .unwrap();
    assert_eq!(p.grupos, [Grupo { id: 43 }]);
    assert_eq!(p.perfil.unwrap().id, 120);
    assert_eq!(p.filhos, [a.clone(), b.clone()]);
    let loaded = db
        .model::<Filho>()
        .preload_belongs_to::<PaiResumo>("pai_id", |p, v| p.pai = v)
        .get(a.id)
        .await?
        .unwrap();
    assert_eq!(loaded.pai.unwrap().nome, "Manaus");
    let rejected: Result<()> = db
        .transaction(async |tx| {
            let mut row = tx.model::<Filho>().for_update().get(a.id).await?.unwrap();
            row.nota = Some("cancelado".into());
            assert_eq!(tx.model::<Filho>().save(&row).await?, 1);
            Err(Error::Invalid("cancelar"))
        })
        .await;
    assert!(matches!(rejected, Err(Error::Invalid("cancelar"))));
    assert_eq!(db.model::<Filho>().get(a.id).await?, Some(a.clone()));
    let tx = db.begin().await?;
    tx.model::<Filho>()
        .filter("id", a.id)
        .update("nome", "não confirmar")
        .await?;
    assert!(tx.model::<Pai>().create(&parent).await.is_err());
    assert!(matches!(tx.commit().await, Err(Error::RollbackOnly)));
    assert_eq!(db.model::<Filho>().get(a.id).await?, Some(a.clone()));
    // A leitura com lock aguardará o rollback assíncrono do handle descartado.
    let abandoned = db.begin().await?;
    abandoned
        .model::<Filho>()
        .filter("id", a.id)
        .delete()
        .await?;
    drop(abandoned);
    let tx = db.begin().await?;
    assert_eq!(
        tx.model::<Filho>().for_update().get(a.id).await?,
        Some(a.clone())
    );
    tx.rollback().await?;
    assert_eq!(
        detach::<Vinculo>(db, "pai_id", 11, "grupo_id", 43).await?,
        1
    );
    assert_eq!(
        db.model::<Filho>()
            .filter("id", b.id)
            .updates(&[("nota", "ok".into()), ("marcado", false.into())])
            .await?,
        1
    );
    assert_eq!(
        db.model::<Filho>()
            .filter("id", b.id)
            .project(&["nota", "marcado"])
            .await?,
        [vec![Value::from("ok"), false.into()]]
    );
    assert_eq!(
        db.model::<Filho>()
            .filter_in("id", [a.id, b.id])
            .delete()
            .await?,
        2
    );
    assert_eq!(db.model::<Filho>().count().await?, 0);
    Ok(())
}

async fn contract(db: Database) -> Result<()> {
    assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
    let plan = plan(db.dialect());
    let m = Migrator::new(&plan)?.with_history("aorm_contract_migrations")?;
    assert_eq!(m.status(&db).await?[0].state, State::Pending);
    assert_eq!(m.up(&db).await?, [1]);
    let result = exercise(&db).await;
    assert_eq!(m.down(&db, 1).await?, [1]);
    result
}
#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "PostgreSQL descartável e ARARA_ORM_TEST=1"]
async fn postgres_contract() -> Result<()> {
    contract(Database::from_postgres(
        arara_db::Postgres::from_env().await?,
    ))
    .await
}
#[cfg(feature = "oracle")]
#[tokio::test]
#[ignore = "Oracle descartável com Instant Client e ARARA_ORM_TEST=1"]
async fn oracle_contract() -> Result<()> {
    contract(Database::from_oracle(arara_db::Oracle::from_env().await?)).await
}
