use arara_orm::{
    Dialect, Error, Executor, Hooks, Kind, Model, NaiveDateTime, Outcome, Query, Result, Statement,
    Value,
};
use std::cell::RefCell;

#[derive(Debug, Model)]
#[arara(table = "aorm_ciclo", hooks)]
struct Item {
    #[arara(generated)]
    id: i64,
    nome: String,
    #[arara(column = "apagado_em", soft_delete)]
    deleted_at: Option<NaiveDateTime>,
    #[arara(skip)]
    exibicao: String,
}
fn item(nome: &str) -> Item {
    Item {
        id: 0,
        nome: nome.into(),
        deleted_at: None,
        exibicao: String::new(),
    }
}
thread_local! { static STEPS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) }; }
fn step(value: &'static str) {
    STEPS.with_borrow_mut(|v| v.push(value));
}
fn steps() -> Vec<&'static str> {
    STEPS.take()
}

impl Hooks for Item {
    fn before_save(&mut self) -> Result<()> {
        step("before_save");
        self.nome = self.nome.trim().to_owned();
        if self.nome == "trocar_id" {
            self.id += 1;
        }
        Ok(())
    }
    fn before_create(&mut self) -> Result<()> {
        step("before_create");
        if self.nome.is_empty() {
            return Err(Error::Invalid("nome vazio"));
        }
        self.nome.make_ascii_uppercase();
        Ok(())
    }
    fn after_create(&self) -> Result<()> {
        step("after_create");
        if self.id < 1 {
            return Err(Error::Decode);
        }
        if self.nome == "RECUSAR" {
            return Err(Error::Invalid("após inserir"));
        }
        Ok(())
    }
    fn after_save(&self) -> Result<()> {
        step("after_save");
        if self.nome == "recusar" {
            return Err(Error::Invalid("após salvar"));
        }
        Ok(())
    }
    fn before_update(changes: &[(&str, Value)]) -> Result<()> {
        step("before_update");
        if changes.iter().any(|(_, v)| v == &Value::from("vetado")) {
            return Err(Error::Invalid("vetado"));
        }
        Ok(())
    }
    fn after_update(n: u64) -> Result<()> {
        step("after_update");
        if n > 1 {
            return Err(Error::Invalid("atualização em massa"));
        }
        Ok(())
    }
    fn before_delete(permanent: bool) -> Result<()> {
        step(if permanent { "purge" } else { "before_delete" });
        Ok(())
    }
    fn after_delete(permanent: bool, n: u64) -> Result<()> {
        step(if permanent { "purged" } else { "after_delete" });
        if n > 1 {
            return Err(Error::Invalid("exclusão em massa"));
        }
        Ok(())
    }
    fn before_restore() -> Result<()> {
        step("before_restore");
        Ok(())
    }
    fn after_restore(_: u64) -> Result<()> {
        step("after_restore");
        Ok(())
    }
    fn after_find(&mut self) -> Result<()> {
        step("after_find");
        self.exibicao = format!("#{} {}", self.id, self.nome);
        Ok(())
    }
}

struct Capture(Dialect);
#[async_trait::async_trait]
impl Executor for Capture {
    fn dialect(&self) -> Dialect {
        self.0
    }
    fn in_transaction(&self) -> bool {
        true
    }
    async fn run(&self, stmt: Statement) -> Result<Outcome> {
        step("sql");
        let rows = if stmt.returning {
            assert_eq!(
                stmt.params,
                [Value::from("ARARA"), Value::Null(Kind::Timestamp)]
            );
            vec![vec![Value::I64(7)]]
        } else if stmt.sql.starts_with("SELECT") {
            vec![vec![
                Value::I64(7),
                Value::from("ARARA"),
                Value::Null(Kind::Timestamp),
            ]]
        } else {
            vec![]
        };
        Ok(Outcome { rows, affected: 1 })
    }
}

#[test]
fn scope_applies_to_all_sql_shapes_and_never_replaces_a_filter() -> Result<()> {
    for dialect in [Dialect::Postgres, Dialect::Oracle] {
        let exec = Capture(dialect);
        let q = || Query::<Item>::new(&exec);
        let del = q().filter("id", 5).delete_sql()?;
        assert!(del.sql.starts_with("UPDATE aorm_ciclo SET apagado_em = "));
        assert!(del.sql.contains(match dialect {
            Dialect::Postgres =>
                "statement_timestamp() AT TIME ZONE 'UTC' WHERE apagado_em IS NULL AND id = $1",
            Dialect::Oracle => "SYS_EXTRACT_UTC(SYSTIMESTAMP) WHERE apagado_em IS NULL AND id = :1",
        }));
        assert_eq!(del.params, [Value::I64(5)]);
        assert!(
            q().filter("id", 5)
                .restore_sql()?
                .sql
                .contains("SET apagado_em = NULL WHERE apagado_em IS NOT NULL AND id = ")
        );
        assert!(
            q().only_deleted()
                .filter("id", 5)
                .force_delete_sql()?
                .sql
                .starts_with("DELETE FROM aorm_ciclo WHERE apagado_em IS NOT NULL")
        );
        assert!(
            q().filter("id", 5)
                .update_sql(&[("nome", "B".into())])?
                .sql
                .contains(" WHERE apagado_em IS NULL AND ")
        );
        assert!(!q().with_deleted().select_sql()?.sql.contains(" WHERE "));
        assert!(
            q().only_deleted()
                .select_sql()?
                .sql
                .ends_with(" WHERE apagado_em IS NOT NULL")
        );
        assert!(matches!(q().delete_sql(), Err(Error::MissingFilter)));
        assert!(matches!(
            q().only_deleted().force_delete_sql(),
            Err(Error::MissingFilter)
        ));
        assert!(matches!(q().restore_sql(), Err(Error::MissingFilter)));
        assert!(matches!(
            q().update_sql(&[("nome", "B".into())]),
            Err(Error::MissingFilter)
        ));
        assert!(
            q().filter("id", 5)
                .update_sql(&[("apagado_em", Value::Null(Kind::Timestamp))])
                .is_err()
        );
        let mut old = item("antigo");
        old.deleted_at = Some(NaiveDateTime::default());
        assert!(q().insert_sql(&old).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn lifecycle_and_protected_fields() -> Result<()> {
    let exec = Capture(Dialect::Postgres);
    let q = || Query::<Item>::new(&exec);
    let _ = steps();
    let original = item(" arara ");
    let mut row = q().create(&original).await?;
    assert_eq!(
        steps(),
        [
            "before_save",
            "before_create",
            "sql",
            "after_create",
            "after_save"
        ]
    );
    assert_eq!(row.id, 7);
    assert_eq!(original.nome, " arara ");
    assert_eq!(q().get(7).await?.unwrap().exibicao, "#7 ARARA");
    assert_eq!(steps(), ["sql", "after_find"]);
    q().save(&row).await?;
    assert_eq!(
        steps(),
        [
            "before_save",
            "before_update",
            "sql",
            "after_update",
            "after_save"
        ]
    );
    q().filter("id", 7).update("nome", "outro").await?;
    assert_eq!(steps(), ["before_update", "sql", "after_update"]);
    q().filter("id", 7).delete().await?;
    assert_eq!(steps(), ["before_delete", "sql", "after_delete"]);
    q().filter("id", 7).restore().await?;
    assert_eq!(steps(), ["before_restore", "sql", "after_restore"]);
    q().filter("id", 7).force_delete().await?;
    assert_eq!(steps(), ["purge", "sql", "purged"]);
    row.nome = "trocar_id".into();
    assert!(q().save(&row).await.is_err());
    assert_eq!(steps(), ["before_save"]);
    assert!(q().filter("id", 7).update("nome", "vetado").await.is_err());
    assert_eq!(steps(), ["before_update"]);
    Ok(())
}

#[cfg(any(feature = "postgres", feature = "oracle"))]
mod live {
    use super::*;
    use arara_orm::Database;

    async fn check(db: &Database) -> Result<()> {
        let q = || db.model::<Item>();
        assert!(q().create(&item("recusar")).await.is_err());
        assert_eq!(q().with_deleted().count().await?, 0);
        let mut a = q().create(&item(" arara ")).await?;
        let b = q().create(&item("maritaca")).await?;
        assert!(q().allow_all().update("nome", "ambos").await.is_err());
        assert!(q().allow_all().delete().await.is_err());
        assert_eq!(q().count().await?, 2);
        a.nome = "recusar".into();
        assert!(q().save(&a).await.is_err());
        assert_eq!(q().get(a.id).await?.unwrap().nome, "ARARA");
        let tx = db.begin().await?;
        tx.model::<Item>().filter("id", b.id).delete().await?;
        assert!(tx.model::<Item>().save(&a).await.is_err());
        assert!(matches!(tx.commit().await, Err(Error::RollbackOnly)));
        assert_eq!(q().count().await?, 2);
        assert_eq!(q().filter("id", a.id).delete().await?, 1);
        assert_eq!(q().filter("id", a.id).delete().await?, 0);
        assert_eq!(q().save(&a).await?, 0);
        assert!(q().get(a.id).await?.is_none());
        assert_eq!(q().pluck::<String>("nome").await?, ["MARITACA"]);
        assert_eq!(q().project(&["id"]).await?, [vec![Value::I64(b.id)]]);
        assert_eq!(q().only_deleted().count().await?, 1);
        assert!(
            q().only_deleted()
                .first()
                .await?
                .unwrap()
                .deleted_at
                .is_some()
        );
        assert_eq!(q().filter("id", a.id).restore().await?, 1);
        assert_eq!(q().filter("id", a.id).restore().await?, 0);
        assert_eq!(q().count().await?, 2);
        q().filter("id", a.id).delete().await?;
        q().only_deleted().filter("id", a.id).force_delete().await?;
        assert_eq!(q().with_deleted().count().await?, 1);
        Ok(())
    }
    async fn run(db: Database) -> Result<()> {
        assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
        assert!(
            matches!(db.plan_migration::<Item>().await?.statements.as_slice(),[sql] if sql.starts_with("CREATE TABLE "))
        );
        assert!(!db.auto_migrate::<Item>().await?.is_empty());
        let result = check(&db).await;
        db.run(Statement::new(
            "DROP TABLE aorm_ciclo".to_owned(),
            vec![],
            vec![],
        ))
        .await?;
        result
    }
    #[cfg(feature = "postgres")]
    #[tokio::test]
    #[ignore = "requer PostgreSQL descartável e ARARA_ORM_TEST=1"]
    async fn postgres_lifecycle() -> Result<()> {
        run(Database::from_postgres(
            arara_orm::db::Postgres::from_env().await?,
        ))
        .await
    }
    #[cfg(feature = "oracle")]
    #[tokio::test]
    #[ignore = "requer Oracle descartável, Oracle Client e ARARA_ORM_TEST=1"]
    async fn oracle_lifecycle() -> Result<()> {
        run(Database::from_oracle(
            arara_orm::db::Oracle::from_env().await?,
        ))
        .await
    }
}
