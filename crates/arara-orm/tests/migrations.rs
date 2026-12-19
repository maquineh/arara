//! Testes de contrato. Os testes ignorados exigem banco descartável e DDL.
use arara_orm::migration::{Migration, Migrator};

const PLAN: Migration<'static> = Migration::new(
    10,
    "clientes",
    &["CREATE TABLE clientes (id INTEGER)"],
    &["DROP TABLE clientes"],
);

#[test]
fn reject_invalid_plans_and_history_identifiers() {
    for m in [
        Migration {
            version: -1,
            ..PLAN
        },
        Migration { version: 0, ..PLAN },
        Migration { name: " ", ..PLAN },
        Migration { up: &[], ..PLAN },
        Migration {
            up: &["/* comentário */ -- fim\n CoMmiT;"],
            ..PLAN
        },
        Migration {
            down: &["ROLLBACK"],
            ..PLAN
        },
        Migration {
            down: &["-- comentário sem comando"],
            ..PLAN
        },
        Migration {
            down: &["  "],
            ..PLAN
        },
    ] {
        assert!(Migrator::new(&[m]).is_err());
    }
    assert!(Migrator::new(&[PLAN, PLAN]).is_err());
    assert!(Migrator::new(&[PLAN, Migration { version: 9, ..PLAN }]).is_err());
    for bad in [
        "",
        "2historico",
        "a.b",
        "app;rows",
        "motivo--",
        "contas\"",
        "a b",
        "área",
        "1234567890123456789012345678901",
    ] {
        assert!(Migrator::new(&[PLAN]).unwrap().with_history(bad).is_err());
    }
}

#[test]
fn checksum_tracks_each_boundary_and_both_scripts() {
    let base = Migration {
        up: &["ab", "c"],
        ..PLAN
    };
    assert_eq!(base.checksum().len(), 64);
    for m in [
        Migration {
            up: &["a", "bc"],
            ..base
        },
        Migration {
            up: &["abc"],
            ..base
        },
        Migration {
            down: &["DROP TABLE cliente"],
            ..base
        },
        Migration {
            version: 11,
            ..base
        },
        Migration {
            name: "outro",
            ..base
        },
    ] {
        assert_ne!(m.checksum(), base.checksum());
    }
}

#[cfg(any(feature = "postgres", feature = "oracle"))]
mod live {
    use super::*;
    use arara_orm::{
        Database, Dialect, Executor, Kind, Result, Statement, Value, migration::State,
    };
    use std::time::{SystemTime, UNIX_EPOCH};

    fn require_scratch() {
        assert_eq!(
            std::env::var("ARARA_ORM_TEST").as_deref(),
            Ok("1"),
            "Use somente um banco descartável"
        );
    }

    #[cfg(feature = "postgres")]
    #[tokio::test]
    #[ignore = "requer PostgreSQL de teste, permissão de DDL e ARARA_ORM_TEST=1"]
    async fn postgres_migrations() -> Result<()> {
        require_scratch();
        let db = Database::from_postgres(arara_db::Postgres::from_env().await?);
        exercise(&db).await
    }

    #[cfg(feature = "oracle")]
    #[tokio::test]
    #[ignore = "requer Oracle Client, esquema de teste com quota de DDL e ARARA_ORM_TEST=1"]
    async fn oracle_migrations() -> Result<()> {
        require_scratch();
        let db = Database::from_oracle(arara_db::Oracle::from_env().await?);
        exercise(&db).await
    }

    async fn execute(db: &Database, sql: String) -> Result<()> {
        db.run(Statement {
            sql,
            params: vec![],
            columns: vec![],
            returning: false,
        })
        .await?;
        Ok(())
    }

    async fn exercise(db: &Database) -> Result<()> {
        let suffix = format!(
            "{:x}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let history = format!("mig_h_{suffix}");
        let table = format!("mig_t_{suffix}");
        let create = format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY, nome VARCHAR(32))");
        let drop_table = format!("DROP TABLE {table}");
        let insert = format!("INSERT INTO {table} (id,nome) VALUES (1,'teste; D''água')");
        let delete = format!("DELETE FROM {table} WHERE id=1");
        let create_script = [create.as_str()];
        let drop_script = [drop_table.as_str()];
        let insert_script = [insert.as_str()];
        let delete_script = [delete.as_str()];
        let plan = [
            Migration::new(10, "tabela", &create_script, &drop_script),
            Migration::new(20, "dado", &insert_script, &delete_script),
        ];
        let m = Migrator::new(&plan)?.with_history(&history)?;
        if matches!(db.dialect(), Dialect::Postgres) {
            let (a, b) = tokio::join!(m.up(db), m.up(db));
            let mut affected = a?;
            affected.extend(b?);
            assert_eq!(affected, [10, 20]);
        } else {
            assert_eq!(m.up(db).await?, [10, 20]);
        }
        assert!(m.up(db).await?.is_empty());
        assert!(
            m.status(db)
                .await?
                .iter()
                .all(|s| s.state == State::Applied)
        );
        let rows = db
            .run(Statement {
                sql: format!("SELECT nome FROM {table}"),
                params: vec![],
                columns: vec![Kind::Text],
                returning: false,
            })
            .await?
            .rows;
        assert_eq!(rows, [vec![Value::Text("teste; D'água".into())]]);
        assert!(m.down(db, 3).await.is_err());
        let altered = [
            plan[0],
            Migration {
                down: &["DELETE FROM outra"],
                ..plan[1]
            },
        ];
        assert!(
            Migrator::new(&altered)?
                .with_history(&history)?
                .up(db)
                .await
                .is_err()
        );
        assert_eq!(m.down(db, 1).await?, [20]);
        assert_eq!(m.status(db).await?[1].state, State::Pending);
        assert_eq!(m.up(db).await?, [20]);
        assert_eq!(m.down(db, 2).await?, [20, 10]);

        // A segunda versão tenta recriar a mesma tabela. PostgreSQL deve
        // reverter o lote inteiro. No Oracle a versão 10 já foi confirmada.
        let broken = [
            plan[0],
            Migration::new(20, "duplicada", &create_script, &drop_script),
        ];
        let failure = Migrator::new(&broken)?.with_history(&history)?;
        assert!(failure.up(db).await.is_err());
        let report = failure.status(db).await?;
        match db.dialect() {
            Dialect::Postgres => {
                assert!(report.iter().all(|s| s.state == State::Pending));
                assert_eq!(m.up(db).await?, [10, 20]);
                assert_eq!(m.down(db, 2).await?, [20, 10]);
            }
            Dialect::Oracle => {
                assert_eq!(report[0].state, State::Applied);
                assert_eq!(report[1].state, State::DirtyUp);
                assert!(failure.up(db).await.is_err());
                assert!(failure.down(db, 1).await.is_err());
                execute(db, drop_table).await?;
            }
        }
        execute(db, format!("DROP TABLE {history}")).await
    }
}
