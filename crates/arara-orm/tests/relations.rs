//! Os testes inspecionam as consultas executadas, inclusive o número de idas ao banco.
use arara_orm::{
    Dialect, Error, Executor, Kind, Model, Outcome, Result, Statement, Value,
    relation::{attach, belongs_to, detach, has_many, has_one, many_to_many},
};
use std::{collections::VecDeque, sync::Mutex};

#[derive(Clone, Debug, PartialEq, Model)]
#[arara(table = "pessoas")]
struct Pessoa {
    id: i64,
}

#[derive(Clone, Debug, PartialEq, Model)]
#[arara(table = "pedidos")]
struct Pedido {
    id: i32,
    #[arara(column = "dono_id")]
    pessoa_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Model)]
#[arara(table = "grupos")]
struct Grupo {
    id: String,
}

#[derive(Clone, Debug, PartialEq, Model)]
#[arara(table = "membros")]
struct Membro {
    id: i64,
    pessoa_id: i64,
    grupo_id: String,
}

struct Mock {
    dialect: Dialect,
    statements: Mutex<Vec<Statement>>,
    results: Mutex<VecDeque<Outcome>>,
}

impl Mock {
    fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            statements: Mutex::default(),
            results: Mutex::default(),
        }
    }
    fn answer<M: Model>(&self, records: &[M]) {
        self.results.lock().unwrap().push_back(Outcome {
            affected: records.len() as u64,
            rows: records.iter().map(Model::values).collect(),
        });
    }
    fn answer_edges(&self, edges: &[(i64, &str)]) {
        let rows = edges
            .iter()
            .map(|(p, g)| vec![Value::I64(*p), Value::from(*g)])
            .collect();
        self.results.lock().unwrap().push_back(Outcome {
            affected: edges.len() as u64,
            rows,
        });
    }
    fn one_affected(&self) {
        self.results.lock().unwrap().push_back(Outcome {
            affected: 1,
            rows: vec![],
        });
    }
}

#[async_trait::async_trait]
impl Executor for Mock {
    fn dialect(&self) -> Dialect {
        self.dialect
    }
    async fn run(&self, stmt: Statement) -> Result<Outcome> {
        self.statements.lock().unwrap().push(stmt);
        Ok(self
            .results
            .lock()
            .unwrap()
            .pop_front()
            .expect("consulta não prevista"))
    }
}

fn pedido(id: i32, pessoa_id: Option<i64>) -> Pedido {
    Pedido { id, pessoa_id }
}
fn membro(id: i64, pessoa_id: i64, grupo: &str) -> Membro {
    Membro {
        id,
        pessoa_id,
        grupo_id: grupo.to_owned(),
    }
}
fn grupo(id: &str) -> Grupo {
    Grupo { id: id.to_owned() }
}

#[tokio::test]
async fn preload_groups_and_preserves_duplicates() -> Result<()> {
    for dialect in [Dialect::Postgres, Dialect::Oracle] {
        let db = Mock::new(dialect);
        let people = [
            Pessoa { id: 2 },
            Pessoa { id: 1 },
            Pessoa { id: 2 },
            Pessoa { id: 3 },
        ];
        let orders = [pedido(1, Some(1)), pedido(2, Some(2)), pedido(3, Some(2))];
        db.answer(&orders);
        let result = has_many::<_, Pedido>(&db, &people, Pedido::COL_PESSOA_ID).await?;
        assert_eq!(
            result,
            vec![
                orders[1..].to_vec(),
                orders[..1].to_vec(),
                orders[1..].to_vec(),
                vec![]
            ]
        );
        let calls = db.statements.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let sql = calls[0].sql.to_ascii_lowercase();
        assert!(sql.contains("dono_id") && sql.contains(" in ") && sql.contains("order by"));
        assert_eq!(
            calls[0].params,
            [Value::I64(2), Value::I64(1), Value::I64(3)]
        );
        let placeholder = match dialect {
            Dialect::Postgres => "$1",
            Dialect::Oracle => ":1",
        };
        assert!(sql.contains(placeholder));
    }
    Ok(())
}

#[tokio::test]
async fn one_to_one_rejects_multiple_rows() -> Result<()> {
    let db = Mock::new(Dialect::Postgres);
    let people = [Pessoa { id: 1 }, Pessoa { id: 2 }];
    let single = pedido(3, Some(2));
    db.answer(std::slice::from_ref(&single));
    let loaded = has_one::<_, Pedido>(&db, &people, "dono_id").await?;
    assert_eq!(loaded, [None, Some(single)]);
    db.answer(&[pedido(4, Some(2)), pedido(5, Some(2))]);
    assert!(matches!(
        has_one::<_, Pedido>(&db, &people, "dono_id").await,
        Err(Error::Relation(_))
    ));
    Ok(())
}

#[tokio::test]
async fn nullable_foreign_key_skips_null_and_groups_repeated_ids() -> Result<()> {
    let db = Mock::new(Dialect::Oracle);
    let orders = [
        pedido(1, None),
        pedido(2, Some(1)),
        pedido(3, Some(99)),
        pedido(4, Some(1)),
    ];
    db.answer(&[Pessoa { id: 1 }]);
    let people = belongs_to::<_, Pessoa>(&db, &orders, "dono_id").await?;
    assert_eq!(
        people,
        [None, Some(Pessoa { id: 1 }), None, Some(Pessoa { id: 1 })]
    );
    assert_eq!(
        db.statements.lock().unwrap()[0].params,
        [Value::I64(1), Value::I64(99)]
    );
    assert_eq!(
        belongs_to::<_, Pessoa>(&db, &orders[..1], "dono_id").await?,
        [None]
    );
    assert!(
        has_many::<Pessoa, Pedido>(&db, &[], "dono_id")
            .await?
            .is_empty()
    );
    assert_eq!(db.statements.lock().unwrap().len(), 1);
    Ok(())
}

#[tokio::test]
async fn many_to_many_preloads_targets_once_in_two_queries() -> Result<()> {
    let db = Mock::new(Dialect::Postgres);
    let people = [Pessoa { id: 1 }, Pessoa { id: 2 }, Pessoa { id: 3 }];
    db.answer_edges(&[(1, "Y"), (2, "X"), (1, "X"), (1, "X")]);
    db.answer(&[grupo("X"), grupo("Y")]);
    let data = many_to_many::<_, Membro, Grupo>(&db, &people, "pessoa_id", "grupo_id").await?;
    assert_eq!(
        data,
        [vec![grupo("X"), grupo("Y")], vec![grupo("X")], vec![]]
    );
    let statements = db.statements.lock().unwrap();
    assert_eq!(statements.len(), 2);
    assert_eq!(statements[0].columns, [Kind::I64, Kind::Text]);
    assert_eq!(statements[0].params.len(), 3);
    assert_eq!(statements[1].params.len(), 2);
    Ok(())
}

#[tokio::test]
async fn empty_many_to_many_avoids_second_query() -> Result<()> {
    let db = Mock::new(Dialect::Postgres);
    db.answer::<Membro>(&[]);
    let data =
        many_to_many::<_, Membro, Grupo>(&db, &[Pessoa { id: 1 }], "pessoa_id", "grupo_id").await?;
    assert_eq!(data, [vec![]]);
    assert_eq!(db.statements.lock().unwrap().len(), 1);
    Ok(())
}

#[tokio::test]
async fn batching_prevents_n_plus_one_and_limits_binds() -> Result<()> {
    let db = Mock::new(Dialect::Oracle);
    let owners: Vec<_> = (1..=1801).map(|id| Pessoa { id }).collect();
    db.answer(&[pedido(1, Some(1))]);
    db.answer(&[pedido(2, Some(901))]);
    db.answer(&[pedido(3, Some(1801))]);
    let loaded = has_many::<_, Pedido>(&db, &owners, "dono_id").await?;
    assert_eq!(loaded.len(), 1801);
    assert_eq!(loaded[0], [pedido(1, Some(1))]);
    assert_eq!(loaded[900], [pedido(2, Some(901))]);
    assert_eq!(loaded[1800], [pedido(3, Some(1801))]);
    let calls = db.statements.lock().unwrap();
    let sizes: Vec<_> = calls.iter().map(|s| s.params.len()).collect();
    assert_eq!(sizes, [900, 900, 1]);
    Ok(())
}

#[tokio::test]
async fn invalid_metadata_prevents_io() {
    let db = Mock::new(Dialect::Oracle);
    let people = [Pessoa { id: 1 }];
    // id é i32 no modelo Pedido. A PK da origem é i64.
    assert!(has_many::<_, Pedido>(&db, &people, "id").await.is_err());
    assert!(
        has_many::<_, Pedido>(&db, &people, "dono_id DESC")
            .await
            .is_err()
    );
    assert!(
        many_to_many::<_, Membro, Pessoa>(&db, &people, "pessoa_id", "pessoa_id")
            .await
            .is_err()
    );
    assert!(
        detach::<Membro>(&db, "pessoa_id", 1_i64, "pessoa_id", 2_i64)
            .await
            .is_err()
    );
    assert!(
        detach::<Membro>(&db, "pessoa_id", 1_i64, "grupo_id", Value::Null(Kind::Text))
            .await
            .is_err()
    );
    assert!(db.statements.lock().unwrap().is_empty());
}

#[tokio::test]
async fn attach_and_detach_operate_only_on_join_model() -> Result<()> {
    let db = Mock::new(Dialect::Postgres);
    let link = membro(4, 8, "d'água");
    db.one_affected();
    let saved = attach(&db, &link).await?;
    assert_eq!(saved, link);
    db.one_affected();
    assert_eq!(
        detach::<Membro>(&db, "pessoa_id", 8, "grupo_id", "d'água").await?,
        1
    );
    let statements = db.statements.lock().unwrap();
    assert_eq!(statements.len(), 2);
    let insert = statements[0].sql.to_ascii_lowercase();
    let delete = statements[1].sql.to_ascii_lowercase();
    assert!(insert.contains("insert into") && insert.contains("membros"));
    assert!(
        delete.contains("delete from") && delete.contains("membros") && delete.contains(" and ")
    );
    assert!(!insert.contains("água") && !delete.contains("água"));
    assert_eq!(
        statements[1].params,
        [Value::I64(8), Value::Text("d'água".to_owned())]
    );
    Ok(())
}

// Os handlers de Axum exigem futuros Send. A checagem também protege as
// consultas que carregam referências por mais de um lote.
#[test]
fn preload_futures_are_send() {
    fn require_send<T: Send>(_: T) {}
    let db = Mock::new(Dialect::Postgres);
    require_send(has_one::<Pessoa, Pedido>(&db, &[], "dono_id"));
    require_send(has_many::<Pessoa, Pedido>(&db, &[], "dono_id"));
    require_send(belongs_to::<Pedido, Pessoa>(&db, &[], "dono_id"));
    require_send(many_to_many::<Pessoa, Membro, Grupo>(
        &db,
        &[],
        "pessoa_id",
        "grupo_id",
    ));
}
