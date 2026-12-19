use arara_orm::{
    Dialect, Executor, Hooks, Kind, Model, NaiveDateTime, Op, Outcome, Query, Result, Statement,
    Value,
};

#[derive(Model)]
#[arara(table = "aorm_j_item", hooks)]
struct Item {
    id: i64,
    nome: String,
    grupo_id: Option<i64>,
    #[arara(soft_delete)]
    apagado: Option<NaiveDateTime>,
    #[arara(skip)]
    carregado: bool,
}

impl Hooks for Item {
    fn after_find(&mut self) -> Result<()> {
        self.carregado = true;
        Ok(())
    }
}

#[derive(Model)]
#[arara(table = "aorm_j_grupo")]
struct Grupo {
    id: i64,
    nome: String,
    #[arara(soft_delete, column = "removido_em")]
    removido: Option<NaiveDateTime>,
}

#[derive(Model)]
#[arara(table = "aorm_j_venda")]
struct Venda {
    id: i64,
    item_id: i64,
    paga: bool,
    #[arara(soft_delete)]
    cancelada: Option<NaiveDateTime>,
}

struct Render(Dialect, Option<&'static str>);
#[async_trait::async_trait]
impl Executor for Render {
    fn dialect(&self) -> Dialect {
        self.0
    }
    fn schema_name(&self) -> Option<&str> {
        self.1
    }
    async fn run(&self, _: Statement) -> Result<Outcome> {
        panic!("a prévia não deve executar SQL")
    }
}

#[test]
fn tenant_scopes_soft_deletes_and_numbered_parameters() -> Result<()> {
    for dialect in [Dialect::Postgres, Dialect::Oracle] {
        let db = Render(dialect, Some("loja"));
        let selected = Query::<Item>::new(&db)
            .filter("id", 12)
            .left_join::<Grupo>("grupo_id", "id")
            .filter_op("t1.nome", Op::Like, "A%' OR 1=1 --")
            .filter_in_subquery(
                "id",
                "item_id",
                Query::<Venda>::new(&db).filter("paga", true),
            )
            .order_desc("t1.nome")
            .offset(2)
            .limit(10)
            .project_sql(&["nome", "t1.nome"])?;
        let prefix = "SELECT t0.nome AS c0, t1.nome AS c1 FROM loja.aorm_j_item t0 LEFT JOIN loja.aorm_j_grupo t1 ON t0.grupo_id = t1.id AND t1.removido_em IS NULL WHERE t0.apagado IS NULL AND t0.id = ";
        let suffix = " ORDER BY t1.nome DESC, t0.id ASC, t1.id ASC";
        let (body, page, tail) = match dialect {
            Dialect::Postgres => (
                "$1 AND t1.nome LIKE $2 AND t0.id IN (SELECT item_id FROM loja.aorm_j_venda WHERE cancelada IS NULL AND paga = $3)",
                " LIMIT $4 OFFSET $5",
                [10, 2],
            ),
            Dialect::Oracle => (
                ":1 AND t1.nome LIKE :2 AND t0.id IN (SELECT item_id FROM loja.aorm_j_venda WHERE cancelada IS NULL AND paga = :3)",
                " OFFSET :4 ROWS FETCH NEXT :5 ROWS ONLY",
                [2, 10],
            ),
        };
        assert_eq!(selected.sql, format!("{prefix}{body}{suffix}{page}"));
        assert_eq!(
            selected.params,
            [
                Value::I64(12),
                Value::from("A%' OR 1=1 --"),
                Value::Bool(true),
                Value::I64(tail[0]),
                Value::I64(tail[1])
            ]
        );
        assert_eq!(selected.columns, [Kind::Text, Kind::Text]);
    }
    Ok(())
}

#[test]
fn chaining_and_independent_visibility() -> Result<()> {
    let db = Render(Dialect::Postgres, None);
    let query = Query::<Grupo>::new(&db)
        .only_deleted()
        .inner_join::<Item>("id", "grupo_id")
        .left_join::<Venda>("t1.id", "item_id")
        .filter("t2.id", None::<i64>)
        .filter_in("t1.id", [2, 4])
        .filter_in_subquery(
            "t1.id",
            "item_id",
            Query::<Venda>::new(&db).with_deleted().filter("id", 5),
        )
        .select_sql()?;
    assert!(query.sql.contains(" INNER JOIN aorm_j_item t1 ON t0.id = t1.grupo_id AND t1.apagado IS NULL LEFT JOIN aorm_j_venda t2 ON t1.id = t2.item_id AND t2.cancelada IS NULL"));
    assert!(query.sql.ends_with("WHERE t0.removido_em IS NOT NULL AND t2.id IS NULL AND t1.id IN ($1, $2) AND t1.id IN (SELECT item_id FROM aorm_j_venda WHERE id = $3)"));
    assert_eq!(query.params, [Value::I64(2), Value::I64(4), Value::I64(5)]);
    let empty = Query::<Item>::new(&db)
        .left_join::<Grupo>("grupo_id", "id")
        .filter_in::<i64>("t1.id", [])
        .select_sql()?;
    assert!(empty.sql.ends_with(" AND 1=0"));
    Ok(())
}

#[test]
fn validates_each_column_type_and_executor() {
    let db = Render(Dialect::Oracle, Some("cliente_a"));
    let other = Render(Dialect::Oracle, Some("cliente_b"));
    let q = || Query::<Item>::new(&db);
    let joined = || q().inner_join::<Grupo>("grupo_id", "id");
    for invalid in [
        "t1.erro",
        "t2.id",
        "t01.id",
        "t1.id DESC",
        "t0.id;",
        "nome, t1.id",
        "t0.*",
        "t1.id.foo",
    ] {
        assert!(joined().project_sql(&[invalid]).is_err());
        assert!(joined().order_by(invalid).select_sql().is_err());
        assert!(joined().filter(invalid, 1).select_sql().is_err());
    }
    assert!(joined().project_sql(&[]).is_err());
    assert!(q().left_join::<Grupo>("t1.id", "id").select_sql().is_err());
    assert!(q().inner_join::<Grupo>("nome", "id").select_sql().is_err());
    assert!(
        q().left_join::<Grupo>("id", "id OR 1=1")
            .select_sql()
            .is_err()
    );
    assert!(joined().filter("t1.id", None::<i64>).select_sql().is_err());
    assert!(joined().filter_in("t1.id", 0..1001).select_sql().is_err());
    assert!(
        joined()
            .filter_in_subquery("t1.id", "id", Query::<Grupo>::new(&other))
            .select_sql()
            .is_err()
    );
    assert!(
        joined()
            .filter_in_subquery("id", "nome", Query::<Grupo>::new(&db))
            .select_sql()
            .is_err()
    );
    assert!(
        joined()
            .filter_in_subquery("id", "id", Query::<Grupo>::new(&db).limit(10))
            .select_sql()
            .is_err()
    );
    assert!(
        q().for_update()
            .left_join::<Grupo>("grupo_id", "id")
            .select_sql()
            .is_err()
    );
    assert!(
        q().filter_in_subquery("id", "id FROM x", Query::<Grupo>::new(&db))
            .select_sql()
            .is_err()
    );
}

#[cfg(any(feature = "postgres", feature = "oracle"))]
mod live {
    use super::*;
    use arara_orm::Database;

    async fn exercise(db: &Database) -> Result<()> {
        db.transaction(async |tx| {
            let items = || tx.model::<Item>();
            let groups = || tx.model::<Grupo>();
            let sales = || tx.model::<Venda>();
            for (id, nome) in [(11, "Papéis"), (12, "Diversos")] {
                groups()
                    .create(&Grupo {
                        id,
                        nome: nome.to_owned(),
                        removido: None,
                    })
                    .await?;
            }
            for (id, nome, grupo_id) in [
                (1, "A", Some(11)),
                (2, "B", Some(12)),
                (3, "C", None),
                (4, "D", Some(11)),
            ] {
                items()
                    .create(&Item {
                        id,
                        nome: nome.to_owned(),
                        grupo_id,
                        apagado: None,
                        carregado: false,
                    })
                    .await?;
            }
            for (id, item_id, paga) in [(21, 1, true), (22, 2, false), (23, 3, true), (24, 1, true)]
            {
                sales()
                    .create(&Venda {
                        id,
                        item_id,
                        paga,
                        cancelada: None,
                    })
                    .await?;
            }
            groups().filter("id", 12).delete().await?;
            items().filter("id", 4).delete().await?;
            sales().filter("id", 23).delete().await?;
            let joined = || items().left_join::<Grupo>("grupo_id", "id");
            let rows = joined().order_by("id").project(&["id", "t1.nome"]).await?;
            assert_eq!(
                rows,
                vec![
                    vec![Value::I64(1), Value::from("Papéis")],
                    vec![Value::I64(2), Value::Null(Kind::Text)],
                    vec![Value::I64(3), Value::Null(Kind::Text)],
                ]
            );
            assert_eq!(joined().filter("t1.id", None::<i64>).count().await?, 2);
            assert_eq!(
                items()
                    .inner_join::<Grupo>("grupo_id", "id")
                    .count()
                    .await?,
                1
            );
            let visible = joined()
                .filter_in_subquery("id", "item_id", sales().filter("paga", true))
                .find()
                .await?;
            assert_eq!(visible.len(), 1);
            assert!(visible[0].carregado);
            assert_eq!(visible[0].id, 1);
            let paged = items()
                .filter_in_subquery("id", "item_id", sales().with_deleted().filter("paga", true))
                .order_by("nome")
                .limit(1)
                .offset(1)
                .find()
                .await?;
            assert_eq!(paged[0].id, 3);
            let chained = groups()
                .inner_join::<Item>("id", "grupo_id")
                .inner_join::<Venda>("t1.id", "item_id")
                .limit(1);
            assert_eq!(chained.count().await?, 2);
            Ok(())
        })
        .await
    }

    async fn run(db: Database) -> Result<()> {
        assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
        for plan in [
            db.plan_migration::<Item>().await?,
            db.plan_migration::<Grupo>().await?,
            db.plan_migration::<Venda>().await?,
        ] {
            assert!(matches!(plan.statements.as_slice(),[sql] if sql.starts_with("CREATE TABLE ")));
        }
        assert!(!db.auto_migrate::<Grupo>().await?.is_empty());
        assert!(!db.auto_migrate::<Item>().await?.is_empty());
        assert!(!db.auto_migrate::<Venda>().await?.is_empty());
        let result = tokio::spawn({
            let db = db.clone();
            async move { exercise(&db).await }
        })
        .await;
        for name in [Venda::TABLE, Item::TABLE, Grupo::TABLE] {
            db.run(Statement::new(format!("DROP TABLE {name}"), vec![], vec![]))
                .await?;
        }
        result.unwrap()
    }
    #[cfg(feature = "postgres")]
    #[tokio::test]
    #[ignore = "exige PostgreSQL descartável e ARARA_ORM_TEST=1"]
    async fn postgres_joins() -> Result<()> {
        run(Database::from_postgres(
            arara_orm::db::Postgres::from_env().await?,
        ))
        .await
    }
    #[cfg(feature = "oracle")]
    #[tokio::test]
    #[ignore = "exige Oracle Client, Oracle descartável e ARARA_ORM_TEST=1"]
    async fn oracle_joins() -> Result<()> {
        run(Database::from_oracle(
            arara_orm::db::Oracle::from_env().await?,
        ))
        .await
    }
}
