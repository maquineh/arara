use arara_orm::{
    Dialect, Error, Executor, Hooks, Model, NaiveDateTime, Outcome, Result, Statement, Value,
    cascade::Cascade,
};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(Model)]
#[arara(table = "aorm_cas_pai")]
struct Pai {
    #[arara(generated)]
    id: i64,
    nome: String,
}

#[derive(Model)]
#[arara(table = "aorm_cas_perfil", hooks)]
struct Perfil {
    id: i64,
    pai_id: i64,
    cargo: String,
}

impl Hooks for Perfil {
    fn before_save(&mut self) -> Result<()> {
        if self.cargo == "recusar" {
            return Err(Error::Invalid("cargo recusado"));
        }
        if self.cargo == "trocar" {
            self.pai_id += 1;
        }
        Ok(())
    }
}

#[derive(Model)]
#[arara(table = "aorm_cas_filho")]
struct Filho {
    id: i64,
    #[arara(column = "pai_id")]
    pai: Option<i64>,
    nome: String,
}

#[derive(Model)]
#[arara(table = "aorm_cas_grupo")]
struct Grupo {
    id: i64,
    #[arara(soft_delete)]
    removido: Option<NaiveDateTime>,
}

#[derive(Model)]
#[arara(table = "aorm_cas_pivot")]
struct Vinculo {
    #[arara(generated)]
    id: i64,
    pai_id: i64,
    grupo_id: i64,
    papel: String,
}

fn pai() -> Pai {
    Pai {
        id: 0,
        nome: "Paulo".into(),
    }
}
fn perfil(cargo: &str) -> Perfil {
    Perfil {
        id: 1,
        pai_id: 0,
        cargo: cargo.into(),
    }
}
fn filho(id: i64) -> Filho {
    Filho {
        id,
        pai: None,
        nome: format!("Filho {id}"),
    }
}
fn grupo(id: i64) -> Grupo {
    Grupo { id, removido: None }
}
fn ligar(p: &Pai, g: &Grupo) -> Vinculo {
    Vinculo {
        id: 0,
        pai_id: p.id,
        grupo_id: g.id,
        papel: "leitor".into(),
    }
}

struct Capture {
    dialect: Dialect,
    calls: Mutex<Vec<Statement>>,
    aborted: AtomicBool,
}

impl Capture {
    fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            calls: Mutex::default(),
            aborted: AtomicBool::new(false),
        }
    }
}

#[async_trait::async_trait]
impl Executor for Capture {
    fn dialect(&self) -> Dialect {
        self.dialect
    }
    fn in_transaction(&self) -> bool {
        true
    }
    fn mark_failed(&self) {
        self.aborted.store(true, Ordering::Release);
    }
    async fn run(&self, stmt: Statement) -> Result<Outcome> {
        let result = if stmt.returning {
            Outcome {
                affected: 1,
                rows: vec![vec![Value::I64(42)]],
            }
        } else if stmt.sql.starts_with("SELECT id FROM aorm_cas_grupo") {
            Outcome {
                affected: stmt.params.len() as u64,
                rows: stmt.params.iter().map(|p| vec![p.clone()]).collect(),
            }
        } else if stmt.sql.starts_with("INSERT") && stmt.sql.contains("aorm_cas_filho") {
            Outcome {
                affected: (stmt.params.len() / 3) as u64,
                rows: vec![],
            }
        } else {
            Outcome {
                affected: 1,
                rows: vec![],
            }
        };
        self.calls.lock().unwrap().push(stmt);
        Ok(result)
    }
}

#[tokio::test]
async fn generated_parent_key_propagates_without_mutating_inputs() -> Result<()> {
    for dialect in [Dialect::Postgres, Dialect::Oracle] {
        let tx = Capture::new(dialect);
        let original = pai();
        let profile = perfil("analista");
        let children = [filho(1), filho(2)];
        let targets = [grupo(17), grupo(14)];
        let result = Cascade::new(&tx, &original)
            .has_one(Perfil::COL_PAI_ID, &profile)
            .has_many(Filho::COL_PAI, &children)
            .many_to_many(Vinculo::COL_PAI_ID, Vinculo::COL_GRUPO_ID, &targets, ligar)
            .create()
            .await?;
        assert_eq!(result.id, 42);
        assert_eq!(original.id, 0);
        assert_eq!(profile.pai_id, 0);
        assert_eq!(children[0].pai, None);
        let log = tx.calls.lock().unwrap();
        assert_eq!(log.len(), 6);
        assert_eq!(log[1].params[1], 42_i64.into());
        assert_eq!(log[2].params[1], 42_i64.into());
        assert_eq!(log[2].params[4], 42_i64.into());
        assert!(log[3].sql.contains("removido IS NULL"));
        assert!(log[3].sql.ends_with("ORDER BY id ASC FOR UPDATE"));
        assert_eq!(log[3].params, [14_i64.into(), 17_i64.into()]);
        assert_eq!(
            log[4].params,
            [42_i64.into(), 17_i64.into(), "leitor".into()]
        );
        assert_eq!(
            log[5].params,
            [42_i64.into(), 14_i64.into(), "leitor".into()]
        );
        assert!(!tx.aborted.load(Ordering::Acquire));
    }
    Ok(())
}

#[tokio::test]
async fn invalid_key_or_factory_or_hook_poisons_borrowed_tx() {
    for key in ["nao_existe", "nome", "id"] {
        let tx = Capture::new(Dialect::Postgres);
        assert!(matches!(
            Cascade::new(&tx, &pai())
                .has_one(key, &filho(8))
                .create()
                .await,
            Err(Error::Relation(_))
        ));
        assert!(tx.aborted.load(Ordering::Acquire));
    }
    let tx = Capture::new(Dialect::Oracle);
    assert!(matches!(
        Cascade::new(&tx, &pai())
            .many_to_many("pai_id", "grupo_id", &[grupo(5)], |p, g| {
                let mut link = ligar(p, g);
                link.grupo_id += 1;
                link
            })
            .create()
            .await,
        Err(Error::Relation(_))
    ));
    assert!(tx.aborted.load(Ordering::Acquire));
    let tx = Capture::new(Dialect::Postgres);
    assert!(matches!(
        Cascade::new(&tx, &pai())
            .has_one("pai_id", &perfil("trocar"))
            .create()
            .await,
        Err(Error::Relation(_))
    ));
    assert!(tx.aborted.load(Ordering::Acquire));
}

#[tokio::test]
async fn repeated_target_fails_before_pivot() {
    let tx = Capture::new(Dialect::Postgres);
    let groups = [grupo(3), grupo(3)];
    assert!(matches!(
        Cascade::new(&tx, &pai())
            .many_to_many("pai_id", "grupo_id", &groups, ligar)
            .create()
            .await,
        Err(Error::Relation(_))
    ));
    assert_eq!(tx.calls.lock().unwrap().len(), 1);
    assert!(tx.aborted.load(Ordering::Acquire));
}

#[tokio::test]
async fn save_constrains_the_update_to_children_of_the_given_parent() -> Result<()> {
    let tx = Capture::new(Dialect::Postgres);
    let original = Pai {
        id: 22,
        nome: "Pai".into(),
    };
    Cascade::new(&tx, &original)
        .has_many("pai_id", &[filho(71)])
        .save()
        .await?;
    let log = tx.calls.lock().unwrap();
    assert_eq!(log.len(), 2);
    assert!(log[1].sql.ends_with("WHERE pai_id = $3 AND id = $4"));
    assert_eq!(
        log[1].params,
        [
            22_i64.into(),
            "Filho 71".into(),
            22_i64.into(),
            71_i64.into()
        ]
    );
    assert!(log.iter().all(|s| s.sql.starts_with("UPDATE ")));
    Ok(())
}

#[cfg(any(feature = "postgres", feature = "oracle"))]
mod live {
    use super::*;
    use arara_orm::{
        Database,
        migration::{Migration, Migrator},
    };
    async fn exercise(db: &Database) -> Result<()> {
        let groups = [grupo(14), grupo(16)];
        db.model::<Grupo>().create_in_batches(&groups, 8).await?;
        let mut parent = Cascade::new(db, &pai())
            .has_one(Perfil::COL_PAI_ID, &perfil("arquiteto"))
            .has_many(Filho::COL_PAI, &[filho(11), filho(12)])
            .many_to_many("pai_id", "grupo_id", &groups, ligar)
            .create()
            .await?;
        assert!(parent.id > 0);
        assert_eq!(
            db.model::<Perfil>().get(1).await?.unwrap().pai_id,
            parent.id
        );
        assert_eq!(
            db.model::<Filho>().get(11).await?.unwrap().pai,
            Some(parent.id)
        );
        assert_eq!(
            db.model::<Vinculo>()
                .filter("pai_id", parent.id)
                .count()
                .await?,
            2
        );
        parent.nome = "Atualizado".into();
        let mut child = filho(11);
        child.nome = "Novo".into();
        Cascade::new(db, &parent)
            .has_many("pai_id", &[child])
            .save()
            .await?;
        assert_eq!(db.model::<Filho>().get(11).await?.unwrap().nome, "Novo");
        assert_eq!(db.model::<Filho>().count().await?, 2);
        assert_eq!(db.model::<Vinculo>().count().await?, 2);
        let other = Cascade::new(db, &pai())
            .has_one("pai_id", &filho(13))
            .create()
            .await?;
        parent.nome = "Reverter".into();
        assert!(matches!(
            Cascade::new(db, &parent)
                .has_one("pai_id", &filho(13))
                .save()
                .await,
            Err(Error::NotFound)
        ));
        assert_eq!(
            db.model::<Pai>().get(parent.id).await?.unwrap().nome,
            "Atualizado"
        );
        assert_eq!(
            db.model::<Filho>().get(13).await?.unwrap().pai,
            Some(other.id)
        );
        db.model::<Grupo>().filter("id", 14).delete().await?;
        assert!(matches!(
            Cascade::new(db, &pai())
                .has_one("pai_id", &filho(21))
                .many_to_many("pai_id", "grupo_id", &groups, ligar)
                .create()
                .await,
            Err(Error::NotFound)
        ));
        assert!(db.model::<Filho>().get(21).await?.is_none());
        assert_eq!(db.model::<Pai>().count().await?, 2);
        let tx = db.begin().await?;
        assert!(matches!(
            Cascade::new(&tx, &pai())
                .has_one("pai_id", &perfil("recusar"))
                .create()
                .await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(tx.commit().await, Err(Error::RollbackOnly)));
        assert_eq!(db.model::<Pai>().count().await?, 2);
        assert!(
            Cascade::new(db, &pai())
                .has_one("pai_id", &filho(11))
                .create()
                .await
                .is_err()
        );
        assert_eq!(db.model::<Pai>().count().await?, 2);
        Ok(())
    }
    async fn contract(db: Database) -> Result<()> {
        assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
        let (integer, text) = match db.dialect() {
            Dialect::Postgres => ("BIGINT", "VARCHAR(80)"),
            Dialect::Oracle => ("NUMBER(19)", "VARCHAR2(80 CHAR)"),
        };
        let up = [
            format!(
                "CREATE TABLE aorm_cas_pai (id {integer} GENERATED ALWAYS AS IDENTITY PRIMARY KEY, nome {text} NOT NULL)"
            ),
            format!(
                "CREATE TABLE aorm_cas_perfil (id {integer} PRIMARY KEY, pai_id {integer} NOT NULL UNIQUE REFERENCES aorm_cas_pai(id), cargo {text} NOT NULL)"
            ),
            format!(
                "CREATE TABLE aorm_cas_filho (id {integer} PRIMARY KEY, pai_id {integer} REFERENCES aorm_cas_pai(id), nome {text} NOT NULL)"
            ),
            format!(
                "CREATE TABLE aorm_cas_grupo (id {integer} PRIMARY KEY, removido TIMESTAMP(6))"
            ),
            format!(
                "CREATE TABLE aorm_cas_pivot (id {integer} GENERATED ALWAYS AS IDENTITY PRIMARY KEY, pai_id {integer} NOT NULL REFERENCES aorm_cas_pai(id), grupo_id {integer} NOT NULL REFERENCES aorm_cas_grupo(id), papel {text} NOT NULL, UNIQUE(pai_id,grupo_id))"
            ),
        ];
        let commands = up.each_ref().map(String::as_str);
        let plan = [Migration::new(
            1,
            "cascata",
            &commands,
            &[
                "DROP TABLE aorm_cas_pivot",
                "DROP TABLE aorm_cas_grupo",
                "DROP TABLE aorm_cas_filho",
                "DROP TABLE aorm_cas_perfil",
                "DROP TABLE aorm_cas_pai",
            ],
        )];
        let migrator = Migrator::new(&plan)?.with_history("aorm_cas_migrations")?;
        assert_eq!(migrator.up(&db).await?, [1]);
        let result = exercise(&db).await;
        assert_eq!(migrator.down(&db, 1).await?, [1]);
        result
    }
    #[tokio::test]
    #[cfg(feature = "postgres")]
    #[ignore = "requer PostgreSQL descartável e ARARA_ORM_TEST=1"]
    async fn postgres_cascade() -> Result<()> {
        contract(Database::from_postgres(
            arara_orm::db::Postgres::from_env().await?,
        ))
        .await
    }
    #[tokio::test]
    #[cfg(feature = "oracle")]
    #[ignore = "requer Oracle descartável com Oracle Client e ARARA_ORM_TEST=1"]
    async fn oracle_cascade() -> Result<()> {
        contract(Database::from_oracle(
            arara_orm::db::Oracle::from_env().await?,
        ))
        .await
    }
}
