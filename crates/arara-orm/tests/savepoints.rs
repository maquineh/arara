//! Execute somente em um esquema descartável com a tabela de teste ausente.
#![cfg(any(feature = "postgres", feature = "oracle"))]

use arara_orm::{Database, Error, Executor, Hooks, Model, Result, Statement, Transaction};
use tokio::sync::oneshot;

#[derive(Model)]
#[arara(table = "aorm_sp4")]
struct Linha {
    id: i64,
}

#[derive(Model)]
#[arara(table = "aorm_sp4", hooks)]
struct Validada {
    id: i64,
}
impl Hooks for Validada {
    fn after_create(&self) -> Result<()> {
        if self.id == 31 {
            return Err(Error::Invalid("hook após INSERT"));
        }
        Ok(())
    }
}

async fn criar(tx: &Transaction, id: i64) -> Result<()> {
    tx.model::<Linha>().create(&Linha { id }).await?;
    Ok(())
}

async fn exercise(db: &Database) -> Result<()> {
    let listar = || db.model::<Linha>().order_by("id").pluck::<i64>("id");
    db.transaction(async |tx| {
        criar(tx, 1).await?;
        // A violação de unicidade aborta o comando do escopo interno.
        let duplicate = tx
            .savepoint(async |inner| {
                criar(inner, 2).await?;
                criar(inner, 1).await
            })
            .await;
        assert!(matches!(duplicate, Err(Error::Db(_))), "{duplicate:?}");
        assert_eq!(tx.model::<Linha>().count().await?, 1);

        let value = tx
            .transaction(async |inner| {
                // O handle do pai não deve intercalar comandos no filho.
                assert!(matches!(criar(tx, 40).await, Err(Error::Invalid(_))));
                assert!(matches!(
                    tx.savepoint(async |_| Ok(())).await,
                    Err(Error::Invalid(_))
                ));
                criar(inner, 3).await?;
                let failure: Result<()> = inner
                    .savepoint(async |child| {
                        criar(child, 4).await?;
                        Err(Error::Invalid("cancelar filho"))
                    })
                    .await;
                assert!(matches!(failure, Err(Error::Invalid("cancelar filho"))));
                inner.savepoint(async |child| criar(child, 5).await).await?;
                Ok("ok")
            })
            .await?;
        assert_eq!(value, "ok");

        // Mesmo se a aplicação esconder a falha, esse escopo não confirma.
        let swallowed = tx
            .savepoint(async |inner| {
                criar(inner, 6).await?;
                assert!(criar(inner, 1).await.is_err());
                assert!(matches!(criar(inner, 7).await, Err(Error::RollbackOnly)));
                Ok(())
            })
            .await;
        assert!(matches!(swallowed, Err(Error::RollbackOnly)));

        // Erro após SQL de um hook no segundo lote desfaz os dois grupos.
        let hooks = tx
            .savepoint(async |inner| {
                inner
                    .model::<Validada>()
                    .create_in_batches(&[Validada { id: 30 }, Validada { id: 31 }], 1)
                    .await?;
                Ok(())
            })
            .await;
        assert!(matches!(hooks, Err(Error::Invalid("hook após INSERT"))));
        criar(tx, 8).await
    })
    .await?;
    assert_eq!(listar().await?, [1, 3, 5, 8]);

    // O sucesso de um savepoint ainda fica submetido ao rollback da raiz.
    let tx = db.begin().await?;
    tx.savepoint(async |inner| criar(inner, 9).await).await?;
    tx.rollback().await?;
    assert_eq!(listar().await?, [1, 3, 5, 8]);

    // Cancela o Future depois que o servidor aceitou a operação.
    let tx = db.begin().await?;
    criar(&tx, 10).await?;
    let (written, wait) = oneshot::channel();
    tokio::select! {
        result = tx.savepoint(async move |inner| {
            criar(inner, 11).await?;
            written.send(()).unwrap();
            std::future::pending::<Result<()>>().await
        }) => panic!("savepoint inesperadamente concluído: {result:?}"),
        ack = wait => ack.unwrap(),
    }
    assert!(matches!(tx.commit().await, Err(Error::RollbackOnly)));
    assert_eq!(listar().await?, [1, 3, 5, 8]);
    Ok(())
}

async fn run(db: Database) -> Result<()> {
    assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
    let plan = db.plan_migration::<Linha>().await?;
    assert!(matches!(plan.statements.as_slice(), [s] if s.starts_with("CREATE TABLE ")));
    assert_eq!(db.auto_migrate::<Linha>().await?, plan);
    let result = tokio::spawn({
        let connection = db.clone();
        async move { exercise(&connection).await }
    })
    .await;
    db.run(Statement::new(
        "DROP TABLE aorm_sp4".to_owned(),
        vec![],
        vec![],
    ))
    .await?;
    result.unwrap()
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "requer PostgreSQL descartável e ARARA_ORM_TEST=1"]
async fn postgres_savepoints() -> Result<()> {
    run(Database::from_postgres(
        arara_orm::db::Postgres::from_env().await?,
    ))
    .await
}

#[cfg(feature = "oracle")]
#[tokio::test]
#[ignore = "requer Oracle descartável, Oracle Client e ARARA_ORM_TEST=1"]
async fn oracle_savepoints() -> Result<()> {
    run(Database::from_oracle(
        arara_orm::db::Oracle::from_env().await?,
    ))
    .await
}
