//! Cria um schema PostgreSQL exclusivo por teste em um banco descartável.
#![cfg(all(feature = "outbox", feature = "postgres"))]
use arara::{
    db::Postgres,
    durable::Event,
    orm::{Database, Error, Executor, Model, Result, Statement},
    outbox::{Dispatch, Outbox, Stats},
};
use serde_json::json;
use std::time::Duration;
use tokio::sync::oneshot;

#[derive(Model)]
#[arara(table = "orders", crate_path = "arara::orm")]
struct Order {
    id: i64,
    quantity: i32,
}

struct Fixture {
    db: Database,
    queue: Outbox,
    name: String,
}
impl Fixture {
    async fn new() -> Result<Self> {
        let db = Database::from_postgres(Postgres::from_env().await?);
        let name = format!("box_{:016x}", rand::random::<u64>());
        db.run(Statement::new(
            format!("CREATE SCHEMA {name}"),
            vec![],
            vec![],
        ))
        .await?;
        let queue = Outbox::new(db.clone(), "acme", Some(&name))?;
        let plan = queue.plan().await?;
        assert_eq!(plan.statements.len(), 3);
        assert_eq!(queue.migrate().await?, plan);
        assert!(queue.plan().await?.is_empty());
        assert!(queue.migrate().await?.is_empty());
        db.schema(&name)?.auto_migrate::<Order>().await?;
        Ok(Self { db, queue, name })
    }

    async fn expedite(&self) -> Result<()> {
        self.db
            .run(Statement::new(
                format!(
                    "UPDATE {}.arara_outbox SET due_ms=0 WHERE due_ms IS NOT NULL",
                    self.name
                ),
                vec![],
                vec![],
            ))
            .await?;
        Ok(())
    }

    async fn close(self) -> Result<()> {
        self.db
            .run(Statement::new(
                format!("DROP SCHEMA {} CASCADE", self.name),
                vec![],
                vec![],
            ))
            .await?;
        Ok(())
    }
}

fn order(id: i64) -> Order {
    Order { id, quantity: 2 }
}

fn event() -> Event {
    Event::new("acme", "orders", json!({"produto":"Maçã","value":42})).unwrap()
}

#[tokio::test]
#[ignore = "requer PostgreSQL descartável e permissão para criar schemas"]
async fn postgres_outbox_business_write_and_event_share_rollback_and_tenant() -> Result<()> {
    let fixture = Fixture::new().await?;
    let q = &fixture.queue;
    let evt = event();
    let schema = fixture.db.schema(&fixture.name)?;
    let result: Result<()> = q
        .transaction(async |tx| {
            tx.model::<Order>().create(&order(1)).await?;
            q.enqueue(tx, &evt).await?;
            Err(Error::Invalid("falha após inserir evento"))
        })
        .await;
    assert!(result.is_err());
    assert_eq!(q.snapshot().await?, Stats::default());
    assert_eq!(schema.model::<Order>().count().await?, 0);
    let wrong = Event::new("bravo", "orders", json!({"x":2})).unwrap();
    let tx = schema.begin().await?;
    tx.model::<Order>().create(&order(1)).await?;
    assert!(q.enqueue(&tx, &wrong).await.is_err());
    assert!(tx.commit().await.is_err());
    assert_eq!(schema.model::<Order>().count().await?, 0);
    let wrong_scope = fixture.db.begin().await?;
    assert!(q.enqueue(&wrong_scope, &evt).await.is_err());
    wrong_scope.rollback().await?;
    q.transaction(async |tx| {
        tx.model::<Order>().create(&order(1)).await?;
        q.enqueue(tx, &evt).await
    })
    .await?;
    assert_eq!(q.snapshot().await?.pending, 1);
    let duplicate = q
        .transaction(async |tx| {
            tx.model::<Order>().create(&order(2)).await?;
            q.enqueue(tx, &evt).await
        })
        .await;
    assert!(duplicate.is_err());
    assert_eq!(schema.model::<Order>().count().await?, 1);
    let other = Outbox::new(fixture.db.clone(), "bravo", Some(&fixture.name))?;
    assert_eq!(other.snapshot().await?, Stats::default());
    assert_eq!(
        other.dispatch_with(|_| async { Ok::<(), ()>(()) }).await?,
        Dispatch::Idle
    );
    fixture.close().await
}

#[tokio::test]
#[ignore = "requer PostgreSQL descartável e permissão para criar schemas"]
async fn postgres_outbox_broker_failure_replay_and_expired_claim() -> Result<()> {
    let fixture = Fixture::new().await?;
    let q = &fixture.queue;
    let evt = event();
    q.transaction(async |tx| q.enqueue(tx, &evt).await).await?;
    for attempt in 1..=12 {
        let result = q
            .dispatch_with(|received| {
                assert_eq!(received, evt);
                async { Err::<(), ()>(()) }
            })
            .await?;
        if attempt < 12 {
            assert_eq!(result, Dispatch::Retry);
            assert_eq!(q.snapshot().await?.retrying, 1);
            assert_eq!(
                q.dispatch_with(|_| async { Ok::<(), ()>(()) }).await?,
                Dispatch::Idle
            );
            fixture.expedite().await?;
        } else {
            assert_eq!(result, Dispatch::Dead);
            assert_eq!(q.snapshot().await?.dead, 1);
        }
    }
    assert_eq!(q.retry_dead().await?, 1);
    assert_eq!(q.retry_dead().await?, 0);
    let worker = q.clone();
    let (claimed, ready) = oneshot::channel();
    let (release, wait) = oneshot::channel();
    let first = tokio::spawn(async move {
        worker
            .dispatch_with(|event| async move {
                claimed.send(event).unwrap();
                wait.await.unwrap();
                Err::<(), ()>(())
            })
            .await
    });
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), ready)
            .await
            .unwrap()
            .unwrap(),
        evt
    );
    assert_eq!(q.snapshot().await?.delivering, 1);
    assert_eq!(
        q.dispatch_with(|_| async { Ok::<(), ()>(()) }).await?,
        Dispatch::Idle
    );
    fixture.expedite().await?;
    let restarted = Outbox::new(fixture.db.clone(), "acme", Some(&fixture.name))?;
    assert_eq!(
        restarted
            .dispatch_with(|received| {
                assert_eq!(received, evt);
                async { Ok::<(), ()>(()) }
            })
            .await?,
        Dispatch::Published
    );
    release.send(()).unwrap();
    assert_eq!(first.await.unwrap()?, Dispatch::Superseded);
    assert_eq!(
        q.snapshot().await?,
        Stats {
            published: 1,
            ..Stats::default()
        }
    );
    fixture.close().await
}

#[tokio::test]
#[ignore = "requer PostgreSQL descartável e permissão para criar schemas"]
async fn postgres_outbox_skips_locked_row_and_deduplicates_concurrent_effects() -> Result<()> {
    let fixture = Fixture::new().await?;
    let q = &fixture.queue;
    let mut a = event();
    a.id = "a".into();
    let mut b = event();
    b.id = "b".into();
    q.transaction(async |tx| {
        q.enqueue(tx, &a).await?;
        q.enqueue(tx, &b).await
    })
    .await?;
    let locked = fixture.db.begin().await?;
    locked
        .run(Statement::new(
            format!(
                "SELECT id FROM {}.arara_outbox WHERE id=$1 FOR UPDATE",
                fixture.name
            ),
            vec!["acme:a".into()],
            vec![arara::orm::Kind::Text],
        ))
        .await?;
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        q.dispatch_with(|received| {
            assert_eq!(received, b);
            async { Ok::<(), ()>(()) }
        }),
    )
    .await
    .unwrap()?;
    assert_eq!(result, Dispatch::Published);
    locked.rollback().await?;
    assert_eq!(q.snapshot().await?.pending, 1);
    let failed = q
        .consume_once("billing", &a, async |tx| {
            tx.model::<Order>().create(&order(1)).await?;
            Err(Error::Invalid("falha transitória"))
        })
        .await;
    assert!(failed.is_err());
    let effect = async || {
        q.consume_once("billing", &a, async |tx| {
            tx.model::<Order>().create(&order(1)).await?;
            Ok(())
        })
        .await
    };
    let (left, right) = tokio::join!(effect(), effect());
    assert_ne!(left?, right?);
    assert!(q.consume_once("warehouse", &a, async |_| Ok(())).await?);
    assert!(!q.consume_once("billing", &a, async |_| Ok(())).await?);
    assert_eq!(
        fixture
            .db
            .schema(&fixture.name)?
            .model::<Order>()
            .count()
            .await?,
        1
    );
    fixture.close().await
}
