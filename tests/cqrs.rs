//! Bancos descartáveis, com contratos comuns para PostgreSQL e Oracle.
#![cfg(all(feature = "cqrs", any(feature = "postgres", feature = "oracle")))]
use arara::{
    cqrs::{Aggregate, Error, EventStore, EventStores, Projection, Record, Result, Versioned},
    orm::{self, Database},
};
use serde::{Deserialize, Serialize};

#[derive(Default, Debug, PartialEq)]
struct Balance(i64);

impl Aggregate for Balance {
    type Command = i64;
    type Event = i64;

    fn decide(&self, amount: i64) -> Result<Vec<i64>> {
        if self.0 + amount < 0 {
            return Err(Error::Rejected("saldo negativo"));
        }
        Ok(vec![amount])
    }

    fn apply(&mut self, event: &i64) -> Result<()> {
        self.0 += event;
        Ok(())
    }
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct Totals {
    credits: i64,
    debits: i64,
}

impl Projection for Totals {
    const NAME: &'static str = "totals-v1";
    type Event = i64;

    fn update(&mut self, record: &Record<i64>) -> Result<()> {
        if record.event >= 0 {
            self.credits += record.event;
        } else {
            self.debits -= record.event;
        }
        Ok(())
    }
}

async fn contract(db: Database, schema: Option<&str>) -> Result<()> {
    let tenant = format!("acme_{:016x}", rand::random::<u64>());
    let store = EventStore::new(db.clone(), &tenant, schema)?;
    let plan = store.plan().await?;
    assert_eq!(store.migrate().await?, plan);
    assert!(store.plan().await?.is_empty());
    assert!(store.migrate().await?.is_empty());
    let other = EventStore::new(db.clone(), "bravo", schema)?;
    let reg = EventStores::new(vec![store.clone(), other.clone()])?;
    assert!(reg.get("unknown").is_none());
    assert_eq!(reg.get(&tenant).unwrap().tenant(), tenant);
    assert!(EventStores::new(vec![store.clone(), store.clone()]).is_err());
    assert!(EventStores::new(vec![]).is_err());
    assert!(EventStore::new(db.clone(), "abc", Some("fake.abc")).is_err());
    assert!(EventStore::new(db.clone(), "", schema).is_err());
    let stream = format!("account-{:016x}", rand::random::<u64>());
    assert!(store.version("bad stream").await.is_err());
    assert!(store.read::<i64>(&stream, 0, 0).await.is_err());
    assert_eq!(store.version(&stream).await?, 0);
    assert!(store.query::<Totals>(&stream).await?.is_none());

    let first = store.execute::<Balance>(&stream, 0, 20).await?;
    assert_eq!(
        first,
        Versioned {
            state: Balance(20),
            version: 1
        }
    );
    assert!(matches!(
        store.execute::<Balance>(&stream, 0, 100).await,
        Err(Error::Conflict {
            expected: 0,
            actual: 1
        })
    ));
    assert!(matches!(
        store.execute::<Balance>(&stream, 1, -21).await,
        Err(Error::Rejected(_))
    ));
    assert_eq!(store.load::<Balance>(&stream).await?, first);
    assert!(store.query::<Totals>(&stream).await?.is_none());
    let view = store.project::<Totals>(&stream).await?;
    assert_eq!(
        view,
        Versioned {
            state: Totals {
                credits: 20,
                debits: 0
            },
            version: 1
        }
    );
    assert_eq!(store.append(&stream, 1, &[-3i64, 4, -6]).await?, 4);
    let restarted = EventStore::new(db, &tenant, schema)?;
    assert_eq!(restarted.query::<Totals>(&stream).await?, Some(view));
    assert_eq!(
        restarted.load::<Balance>(&stream).await?,
        Versioned {
            state: Balance(15),
            version: 4
        }
    );
    let current = restarted.project::<Totals>(&stream).await?;
    assert_eq!(
        current,
        Versioned {
            state: Totals {
                credits: 24,
                debits: 9
            },
            version: 4
        }
    );
    assert_eq!(restarted.project::<Totals>(&stream).await?, current);
    assert_eq!(restarted.rebuild::<Totals>(&stream).await?, current);
    assert_eq!(store.query::<Totals>(&stream).await?, Some(current));
    let records = store.read::<i64>(&stream, 1, 2).await?;
    assert_eq!(
        records
            .iter()
            .map(|r| (r.version, r.event))
            .collect::<Vec<_>>(),
        [(2, -3), (3, 4)]
    );
    assert_ne!(records[0].id, records[1].id);
    assert_eq!(records, restarted.read::<i64>(&stream, 1, 2).await?);
    assert!(store.read::<i64>(&stream, 4, 2).await?.is_empty());
    assert!(matches!(
        store.read::<String>(&stream, 0, 1).await,
        Err(Error::Codec)
    ));

    // Até no mesmo schema os identificadores e as consultas separam os tenants.
    assert_eq!(other.version(&stream).await?, 0);
    assert!(other.query::<Totals>(&stream).await?.is_none());
    assert_eq!(other.append(&stream, 0, &[99i64]).await?, 1);
    assert_eq!(other.project::<Totals>(&stream).await?.state.credits, 99);
    assert_eq!(
        store.query::<Totals>(&stream).await?.unwrap().state.credits,
        24
    );
    assert_ne!(
        store.read::<i64>(&stream, 0, 1).await?[0].id,
        other.read::<i64>(&stream, 0, 1).await?[0].id
    );
    Ok(())
}

#[cfg(feature = "oracle")]
#[tokio::test]
#[ignore = "exige Oracle Client, schema descartável e ARARA_CQRS_ORACLE_TEST=1"]
async fn oracle_cqrs_contract() -> Result<()> {
    assert_eq!(std::env::var("ARARA_CQRS_ORACLE_TEST").as_deref(), Ok("1"));
    let db = Database::from_oracle(
        arara::db::Oracle::from_env()
            .await
            .map_err(orm::Error::from)?,
    );
    contract(db, None).await
}

#[cfg(feature = "postgres")]
mod postgres {
    use super::*;
    use arara::orm::{Executor, Statement};

    struct Fixture {
        db: Database,
        schema: String,
    }

    impl Fixture {
        async fn new() -> Result<Self> {
            let db = Database::from_postgres(
                arara::db::Postgres::from_env()
                    .await
                    .map_err(orm::Error::from)?,
            );
            let schema = format!("cqrs_{:016x}", rand::random::<u64>());
            db.run(Statement::new(
                format!("CREATE SCHEMA {schema}"),
                vec![],
                vec![],
            ))
            .await?;
            Ok(Self { db, schema })
        }

        async fn store(&self) -> Result<EventStore> {
            let store = EventStore::new(self.db.clone(), "acme", Some(&self.schema))?;
            store.migrate().await?;
            Ok(store)
        }

        async fn close(self) -> Result<()> {
            self.db
                .run(Statement::new(
                    format!("DROP SCHEMA {} CASCADE", self.schema),
                    vec![],
                    vec![],
                ))
                .await?;
            Ok(())
        }
    }

    #[tokio::test]
    #[ignore = "requer PostgreSQL de teste com permissão de criação de schemas"]
    async fn postgres_cqrs_contract() -> Result<()> {
        let f = Fixture::new().await?;
        let store = EventStore::new(f.db.clone(), "acme", Some(&f.schema))?;
        let plan = store.plan().await?;
        assert_eq!(plan.statements.len(), 3);
        assert!(
            plan.statements
                .iter()
                .all(|sql| sql.contains(&format!("{}.arara_", f.schema)))
        );
        contract(f.db.clone(), Some(&f.schema)).await?;
        f.close().await
    }

    #[tokio::test]
    #[ignore = "requer PostgreSQL de teste com permissão de criação de schemas"]
    async fn postgres_cqrs_optimistic_concurrency_and_atomicity() -> Result<()> {
        let f = Fixture::new().await?;
        let store = f.store().await?;
        for expected in 0..=1 {
            let (a, b) = tokio::join!(
                store.append("one", expected, &[2i64]),
                store.append("one", expected, &[3i64])
            );
            let (winner, loser) = if a.is_ok() { (a, b) } else { (b, a) };
            assert_eq!(winner?, expected + 1);
            assert!(
                matches!(loser,Err(Error::Conflict {expected: e,actual}) if e == expected && actual == expected+1)
            );
        }
        let old = store.load::<Balance>("one").await?;
        assert_eq!(old.version, 2);
        let result = store
            .execute_with::<Balance>("one", 2, 7, async |tx, events| {
                assert_eq!(events, [7]);
                assert_eq!(tx.schema_name(), Some(f.schema.as_str()));
                let stmt = Statement::new(
                    format!("SELECT count(*) FROM {}.arara_events", f.schema),
                    vec![],
                    vec![orm::Kind::I64],
                );
                assert_eq!(tx.run(stmt).await?.rows, [vec![orm::Value::I64(3)]]);
                Err(orm::Error::Invalid("cancelar transação"))
            })
            .await;
        assert!(matches!(
            result,
            Err(Error::Database(orm::Error::Invalid(_)))
        ));
        assert_eq!(store.load::<Balance>("one").await?, old);
        assert_eq!(store.append("one", 2, &[8i64]).await?, 3);
        assert_eq!(store.read::<i64>("one", 2, 1).await?[0].event, 8);
        f.close().await
    }

    #[tokio::test]
    #[ignore = "requer PostgreSQL de teste com permissão de criação de schemas"]
    async fn postgres_cqrs_paged_replay_and_incomplete_history() -> Result<()> {
        let f = Fixture::new().await?;
        let store = f.store().await?;
        let page = vec![2i64; 128];
        assert_eq!(store.append("two", 0, &page).await?, 128);
        assert_eq!(store.append("two", 128, &page).await?, 256);
        assert_eq!(store.append("two", 256, &[-4i64]).await?, 257);
        assert_eq!(store.load::<Balance>("two").await?.state, Balance(508));
        let original = store.project::<Totals>("two").await?;
        assert_eq!(
            original.state,
            Totals {
                credits: 512,
                debits: 4
            }
        );
        // Corrupção simulada em banco descartável, fora da API append-only.
        let stmt = Statement::new(
            format!("DELETE FROM {}.arara_events WHERE revision = 129", f.schema),
            vec![],
            vec![],
        );
        assert_eq!(f.db.run(stmt).await?.affected, 1);
        assert!(matches!(
            store.load::<Balance>("two").await,
            Err(Error::Inconsistent)
        ));
        assert!(matches!(
            store.rebuild::<Totals>("two").await,
            Err(Error::Inconsistent)
        ));
        assert_eq!(store.query::<Totals>("two").await?, Some(original));
        f.close().await
    }

    #[cfg(feature = "outbox")]
    #[tokio::test]
    #[ignore = "requer PostgreSQL de teste com permissão de criação de schemas"]
    async fn postgres_cqrs_outbox_roundtrip_and_rollback() -> Result<()> {
        use arara::{durable::Event, outbox::Outbox};
        let f = Fixture::new().await?;
        let store = f.store().await?;
        let queue = Outbox::new(f.db.clone(), store.tenant(), Some(&f.schema))?;
        queue.migrate().await?;
        let id = store.event_id("sale", 1)?;
        assert!(store.event_id("sale", 0).is_err());
        let subscriber = store.clone();
        let outbox = queue.clone();
        let receipt = tokio::spawn(async move {
            subscriber
                .execute_with::<Balance>("sale", 0, 10, async |tx, events| {
                    let event = Event {
                        id,
                        tenant: subscriber.tenant().into(),
                        topic: "account".into(),
                        data: events[0].into(),
                    };
                    outbox.enqueue(tx, &event).await
                })
                .await
        })
        .await
        .unwrap()?;
        assert_eq!(receipt.state, Balance(10));
        assert_eq!(queue.snapshot().await?.pending, 1);
        let record = store.read::<i64>("sale", 0, 1).await?.pop().unwrap();
        assert_eq!(record.id, store.event_id("sale", 1)?);
        // A colisão na Outbox ocorre depois de inserir o evento da versão 2.
        let duplicate = Event {
            id: record.id.clone(),
            tenant: store.tenant().into(),
            topic: "account".into(),
            data: 20.into(),
        };
        let result = store
            .append_with("sale", 1, &[20i64], async |tx| {
                queue.enqueue(tx, &duplicate).await
            })
            .await;
        assert!(matches!(result, Err(Error::Database(_))));
        assert_eq!(store.version("sale").await?, 1);
        assert_eq!(queue.snapshot().await?.pending, 1);
        queue
            .dispatch_with(|msg| async move {
                assert_eq!(msg.id, record.id);
                assert_eq!(msg.data, record.event);
                Ok::<_, ()>(())
            })
            .await?;
        assert_eq!(queue.snapshot().await?.published, 1);
        f.close().await
    }
}
