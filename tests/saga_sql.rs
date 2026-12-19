//! Duas réplicas com pools independentes, no mesmo diário SQL descartável.
#![cfg(all(feature = "saga-sql", any(feature = "postgres", feature = "oracle")))]

use arara::{
    orm::{Database, Executor, Statement},
    saga::{Error, Saga, SagaStore, Status, StepError},
};
use serde_json::json;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;

type Result = std::result::Result<(), Box<dyn std::error::Error>>;

struct Replicas {
    db: Database,
    table: String,
    a: SagaStore,
    b: SagaStore,
}

impl Replicas {
    async fn create(
        db: Database,
        second: Database,
        schema: Option<&str>,
    ) -> std::result::Result<Self, Box<dyn std::error::Error>> {
        assert!(matches!(
            SagaStore::sql(db.clone(), Some("unsafe.schema")),
            Err(Error::Configuration)
        ));
        let a = SagaStore::sql(db.clone(), schema)?;
        let b = SagaStore::sql(second, schema)?;
        assert!(a.is_distributed() && b.is_distributed());
        let plan = a.plan().await?;
        assert_eq!(
            plan.statements.len(),
            2,
            "use um schema descartável sem diário"
        );
        assert_eq!(b.migrate().await?, plan);
        assert!(a.plan().await?.is_empty());
        assert!(a.migrate().await?.is_empty());
        let table = schema.map_or_else(
            || "arara_sagas_v2".to_owned(),
            |name| format!("{name}.arara_sagas_v2"),
        );
        Ok(Self { db, table, a, b })
    }

    async fn expedite(&self, assignment: &str) -> Result {
        self.db
            .run(Statement::new(
                format!("UPDATE {} SET {assignment}", self.table),
                vec![],
                vec![],
            ))
            .await?;
        Ok(())
    }

    async fn concurrency(&self) -> Result {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let saga = Saga::new("compra-v1")?.step(
            "reservar",
            move |ctx| {
                counter.fetch_add(1, Ordering::SeqCst);
                async move { Ok(json!({"chave":ctx.idempotency_key,"valor":ctx.input})) }
            },
            |_| async { Ok(()) },
        )?;
        // Maior que um bind VARCHAR2. O documento também cruza fronteiras UTF-8.
        let input = json!({"texto":"ação🦜".repeat(1600)});
        let (a, b) = tokio::join!(
            self.a.run(&saga, "acme", "42", input.clone()),
            self.b.run(&saga, "acme", "42", input.clone())
        );
        assert!(a.is_ok() || b.is_ok());
        for result in [a, b] {
            match result {
                Ok(value) => assert_eq!(value.status, Status::Completed),
                Err(other) => assert_eq!(other, Error::Busy),
            }
        }
        let replay = self.b.run(&saga, "acme", "42", input.clone()).await?;
        assert_eq!(replay.outputs["reservar"]["valor"], input);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let other = self.a.run(&saga, "outro", "42", input).await?;
        assert_ne!(other.outputs, replay.outputs);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(matches!(
            self.a.run(&saga, "acme", "42", json!({})).await,
            Err(Error::Conflict)
        ));
        let snapshot = self.a.snapshot().await?;
        assert_eq!(snapshot.completed, 2);
        assert_eq!(snapshot.recent.len(), 2);
        let visible = serde_json::to_string(&snapshot)?;
        assert!(
            !visible.contains("acme") && !visible.contains("chave") && !visible.contains("ação")
        );
        Ok(())
    }

    async fn fencing(&self) -> Result {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let keys = Arc::new(Mutex::new(Vec::new()));
        let (start, finish, calls) = (entered.clone(), release.clone(), keys.clone());
        let saga = Saga::new("reserva-v1")?.step(
            "reservar",
            move |ctx| {
                let (start, finish) = (start.clone(), finish.clone());
                calls.lock().unwrap().push(ctx.idempotency_key);
                async move {
                    if ctx.attempt == 1 {
                        start.notify_one();
                        finish.notified().await;
                    }
                    Ok(json!(ctx.attempt))
                }
            },
            |_| async { Ok(()) },
        )?;
        let first = self.a.run(&saga, "acme", "77", json!({}));
        let takeover = async {
            entered.notified().await;
            assert!(matches!(
                self.b.resume(&saga, "acme", "77").await,
                Err(Error::Busy)
            ));
            assert_eq!(
                self.b.recover(&saga, "acme", 10).await.unwrap().completed,
                0
            );
            // O primeiro handler continua ativo. Force apenas a expiração
            // no diário descartável, sem aguardar o timeout da aplicação.
            self.expedite("lease_until=0").await.unwrap();
            assert_eq!(
                self.b.recover(&saga, "acme", 10).await.unwrap().completed,
                1
            );
            release.notify_one();
        };
        let (late, ()) = tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(first, takeover)
        })
        .await?;
        assert!(matches!(late, Err(Error::LeaseLost)));
        let outcome = self.a.resume(&saga, "acme", "77").await?;
        assert_eq!(outcome.outputs["reservar"], 2);
        let keys = keys.lock().unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0], keys[1]);
        Ok(())
    }

    async fn recover(&self) -> Result {
        let saga = Saga::new("faturar-v1")?.step(
            "cobrar",
            |ctx| async move {
                if ctx.attempt == 1 {
                    Err(StepError::Retry)
                } else {
                    Ok(json!(ctx.attempt))
                }
            },
            |_| async { Ok(()) },
        )?;
        assert_eq!(
            self.a.run(&saga, "acme", "88", json!({})).await?.status,
            Status::Pending
        );
        self.expedite("retry_at=9999999999").await?;
        assert_eq!(self.b.recover(&saga, "acme", 10).await?.completed, 0);
        self.expedite("retry_at=0").await?;
        let (one, two) = tokio::join!(
            self.a.recover(&saga, "acme", 10),
            self.b.recover(&saga, "acme", 10),
        );
        assert_eq!(one?.completed + two?.completed, 1);
        let canceled = Saga::new("cancelar-v1")?
            .step(
                "debitar",
                |_| async { Ok(json!(42)) },
                |ctx| async move {
                    assert_eq!(ctx.outputs["debitar"], 42);
                    if ctx.attempt == 1 {
                        Err(StepError::Retry)
                    } else {
                        Ok(())
                    }
                },
            )?
            .step(
                "entregar",
                |_| async { Err(StepError::Reject) },
                |_| async { Ok(()) },
            )?;
        assert_eq!(
            self.b.run(&canceled, "acme", "99", json!({})).await?.status,
            Status::Failed
        );
        assert_eq!(self.a.recover(&canceled, "acme", 10).await?.compensated, 0);
        let outcome = self.a.resume(&canceled, "acme", "99").await?;
        assert_eq!(outcome.status, Status::Compensated);
        assert_eq!(outcome.rejected_step.as_deref(), Some("entregar"));
        assert!(outcome.outputs.is_empty());
        assert_eq!(self.b.snapshot().await?.compensated, 1);
        Ok(())
    }
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "PostgreSQL descartável com DDL e ARARA_ORM_TEST=1"]
async fn postgres_saga_distributed_leases_recovery_and_compensation() -> Result {
    use arara::db::Postgres;
    assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
    let db = Database::from_postgres(Postgres::from_env().await?);
    let second = Database::from_postgres(Postgres::from_env().await?);
    let name = format!("saga_{:016x}", rand::random::<u64>());
    db.run(Statement::new(
        format!("CREATE SCHEMA {name}"),
        vec![],
        vec![],
    ))
    .await?;
    let replica = Replicas::create(db, second, Some(&name)).await?;
    replica.concurrency().await?;
    replica.fencing().await?;
    replica.recover().await?;
    replica
        .db
        .run(Statement::new(
            format!("DROP INDEX {name}.arara_sagas_due_v2"),
            vec![],
            vec![],
        ))
        .await?;
    assert_eq!(replica.a.migrate().await?.statements.len(), 1);
    replica
        .db
        .run(Statement::new(
            format!("DROP SCHEMA {name} CASCADE"),
            vec![],
            vec![],
        ))
        .await?;
    Ok(())
}

#[cfg(feature = "oracle")]
#[tokio::test]
#[ignore = "Oracle Client e schema exclusivo sem diário com DDL e ARARA_ORM_TEST=1"]
async fn oracle_saga_distributed_leases_recovery_and_compensation() -> Result {
    use arara::db::Oracle;
    assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
    let db = Database::from_oracle(Oracle::from_env().await?);
    let second = Database::from_oracle(Oracle::from_env().await?);
    let replica = Replicas::create(db, second, None).await?;
    replica.concurrency().await?;
    replica.fencing().await?;
    replica.recover().await?;
    replica
        .db
        .run(Statement::new(
            "DROP TABLE arara_sagas_v2 PURGE",
            vec![],
            vec![],
        ))
        .await?;
    Ok(())
}
