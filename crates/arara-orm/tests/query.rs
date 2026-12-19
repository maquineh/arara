use arara_orm::{
    Dialect, Error, Executor, Kind, Model, Op, Outcome, Query, Result, Statement, Value,
};

struct Render(Dialect, bool);
#[async_trait::async_trait]
impl Executor for Render {
    fn dialect(&self) -> Dialect {
        self.0
    }
    fn in_transaction(&self) -> bool {
        self.1
    }
    async fn run(&self, _: Statement) -> Result<Outcome> {
        panic!("SQL inesperado")
    }
}
const PG: Render = Render(Dialect::Postgres, false);
const ORA: Render = Render(Dialect::Oracle, false);

#[derive(Clone, Model)]
#[arara(table = "app.clientes")]
struct Cliente {
    #[arara(generated)]
    id: i64,
    nome: String,
    idade: Option<i32>,
    ativo: bool,
}
fn sample() -> Cliente {
    Cliente {
        id: 0,
        nome: "D'Água 🦜".into(),
        idade: None,
        ativo: true,
    }
}

#[test]
fn paginates_and_orders_by_primary_key_on_ties() -> Result<()> {
    for (db, end, nums) in [
        (&PG, "LIMIT $2 OFFSET $3", [10_i64, 20_i64]),
        (&ORA, "OFFSET :2 ROWS FETCH NEXT :3 ROWS ONLY", [20, 10]),
    ] {
        let q = Query::<Cliente>::new(db)
            .filter("ativo", true)
            .order_desc("idade")
            .limit(10)
            .offset(20)
            .select_sql()?;
        assert!(q.sql.contains("ORDER BY idade DESC, id ASC"));
        assert!(q.sql.ends_with(end));
        assert_eq!(
            q.params,
            [Value::Bool(true), nums[0].into(), nums[1].into()]
        );
    }
    Ok(())
}

#[test]
fn identity_is_a_separate_output_parameter_on_oracle() -> Result<()> {
    for (db, expected) in [
        (
            &PG,
            "INSERT INTO app.clientes (nome, idade, ativo) VALUES ($1, $2, $3) RETURNING id",
        ),
        (
            &ORA,
            "INSERT INTO app.clientes (nome, idade, ativo) VALUES (:1, :2, :3) RETURNING id INTO :4",
        ),
    ] {
        let s = Query::<Cliente>::new(db).insert_sql(&sample())?;
        assert_eq!(s.sql, expected);
        assert_eq!(s.columns, [Kind::I64]);
        assert!(s.returning);
        assert_eq!(
            s.params,
            ["D'Água 🦜".into(), Value::Null(Kind::I32), true.into()]
        );
        assert!(!format!("{s:?}").contains("Água"));
    }
    Ok(())
}

#[test]
fn write_guards_reject_unfiltered_changes_and_ignored_clauses() {
    let q = || Query::<Cliente>::new(&PG);
    let changes = [("nome", Value::from("ajuste"))];
    assert!(matches!(
        q().update_sql(&changes),
        Err(Error::MissingFilter)
    ));
    assert!(matches!(q().delete_sql(), Err(Error::MissingFilter)));
    assert_eq!(
        q().allow_all().delete_sql().unwrap().sql,
        "DELETE FROM app.clientes"
    );
    assert!(q().filter("id", 1).limit(1).delete_sql().is_err());
    assert!(
        q().filter("id", 1)
            .order_by("id")
            .update_sql(&changes)
            .is_err()
    );
    assert!(
        q().allow_all()
            .update_sql(&[("id", 23_i64.into())])
            .is_err()
    );
    assert!(
        q().allow_all()
            .update_sql(&[("nome", "a".into()), ("nome", "b".into())])
            .is_err()
    );
    assert!(q().filter("id", 1).insert_sql(&sample()).is_err());
}

#[test]
fn predicates_use_binds_and_allow_only_mapped_columns() -> Result<()> {
    let value = "x' OR 1=1 --";
    let stmt = Query::<Cliente>::new(&ORA)
        .filter("id", 42)
        .filter_op("idade", Op::Ge, 18)
        .update_sql(&[("nome", value.into()), ("ativo", false.into())])?;
    assert_eq!(
        stmt.sql,
        "UPDATE app.clientes SET nome = :1, ativo = :2 WHERE id = :3 AND idade >= :4"
    );
    assert_eq!(
        stmt.params,
        [value.into(), false.into(), 42_i64.into(), 18_i32.into()]
    );
    for invalid in [
        "x",
        "nome desc",
        "id; DELETE FROM app.clientes",
        "*",
        "app.clientes.id",
    ] {
        assert!(
            Query::<Cliente>::new(&PG)
                .order_by(invalid)
                .select_sql()
                .is_err()
        );
        assert!(
            Query::<Cliente>::new(&PG)
                .filter(invalid, value)
                .delete_sql()
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn null_and_empty_lists_are_explicit() -> Result<()> {
    let q = || Query::<Cliente>::new(&PG);
    let s = q()
        .filter("idade", None::<i32>)
        .filter("ativo", true)
        .select_sql()?;
    assert!(s.sql.ends_with("WHERE idade IS NULL AND ativo = $1"));
    assert_eq!(s.params, [true.into()]);
    let s = q().filter_op("idade", Op::Ne, None::<i32>).select_sql()?;
    assert!(s.sql.ends_with("WHERE idade IS NOT NULL"));
    assert!(
        q().filter_in("id", Vec::<i64>::new())
            .delete_sql()?
            .sql
            .ends_with("WHERE 1=0")
    );
    assert!(q().filter_in("id", 0..1001).select_sql().is_err());
    assert!(q().filter("nome", None::<String>).select_sql().is_err());
    assert!(q().filter("idade", i64::MAX).select_sql().is_err());
    assert!(q().filter("ativo", "yes").select_sql().is_err());
    assert!(q().offset(u64::MAX).select_sql().is_err());
    Ok(())
}

#[test]
fn locking_requires_transaction_and_respects_oracle_limitations() -> Result<()> {
    let tx = Render(Dialect::Oracle, true);
    assert!(
        Query::<Cliente>::new(&PG)
            .for_update()
            .select_sql()
            .is_err()
    );
    let q = Query::<Cliente>::new(&tx).for_update().filter("id", 1);
    assert!(q.select_sql()?.sql.ends_with("WHERE id = :1 FOR UPDATE"));
    assert!(q.limit(1).select_sql().is_err());
    Ok(())
}
