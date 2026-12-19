//! Cada consulta precisa consumir exatamente uma resposta na ordem prevista.
use arara_orm::{
    Dialect, Error, Executor, Hooks, Kind, Model, NaiveDateTime, Outcome, Preload, Query, Result,
    Statement, Value,
};
use std::{collections::VecDeque, sync::Mutex};

#[derive(Model, Debug)]
#[arara(table = "categorias")]
struct Categoria {
    id: i64,
    #[arara(skip)]
    produtos: Vec<Produto>,
}

#[derive(Model, Clone, Debug)]
#[arara(table = "produtos")]
struct Produto {
    id: i64,
    categoria_id: i64,
    marca_id: Option<i64>,
    #[arara(skip)]
    marca: Option<Marca>,
    #[arara(skip)]
    etiquetas: Vec<Etiqueta>,
}

#[derive(Model, Clone, Debug)]
#[arara(table = "marcas", hooks)]
struct Marca {
    id: i64,
    #[arara(soft_delete)]
    excluida_em: Option<NaiveDateTime>,
    #[arara(skip)]
    perfil: Option<Perfil>,
    #[arara(skip)]
    lida: bool,
}

impl Hooks for Marca {
    fn after_find(&mut self) -> Result<()> {
        self.lida = true;
        Ok(())
    }
}

#[derive(Model, Clone, Debug)]
#[arara(table = "perfis")]
struct Perfil {
    id: i64,
    marca_id: i64,
    pais_id: i64,
    #[arara(skip)]
    pais: Option<Pais>,
}

#[derive(Model)]
#[arara(table = "vinculos")]
struct Vinculo {
    id: i64,
    produto_id: i64,
    etiqueta_id: i64,
    #[arara(soft_delete)]
    removido_em: Option<NaiveDateTime>,
}

#[derive(Model, Clone, Debug)]
#[arara(table = "etiquetas")]
struct Etiqueta {
    id: i64,
    pais_id: i64,
    #[arara(skip)]
    pais: Option<Pais>,
}

#[derive(Model, Clone, Debug)]
#[arara(table = "paises")]
struct Pais {
    id: i64,
}

struct Mock {
    dialect: Dialect,
    results: Mutex<VecDeque<Outcome>>,
    calls: Mutex<Vec<Statement>>,
}

impl Mock {
    fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            results: Mutex::default(),
            calls: Mutex::default(),
        }
    }

    fn answer(&self, rows: Vec<Vec<Value>>) {
        self.results.lock().unwrap().push_back(Outcome {
            affected: rows.len() as u64,
            rows,
        });
    }

    fn numbers<const N: usize>(&self, data: &[[i64; N]]) {
        self.answer(
            data.iter()
                .map(|row| row.iter().copied().map(Value::I64).collect())
                .collect(),
        );
    }
}

#[async_trait::async_trait]
impl Executor for Mock {
    fn dialect(&self) -> Dialect {
        self.dialect
    }

    async fn run(&self, sql: Statement) -> Result<Outcome> {
        let response = self
            .results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("consulta inesperada {sql:?}"));
        self.calls.lock().unwrap().push(sql);
        Ok(response)
    }
}

fn plano() -> Preload<Categoria> {
    let marcas = Preload::<Marca>::new().has_one_with::<Perfil>(
        Perfil::COL_MARCA_ID,
        |m, p| m.perfil = p,
        Preload::new().belongs_to::<Pais>(Perfil::COL_PAIS_ID, |p, pais| p.pais = pais),
    );
    let produtos = Preload::<Produto>::new()
        .belongs_to_with::<Marca>(Produto::COL_MARCA_ID, |p, m| p.marca = m, marcas)
        .many_to_many_with::<Vinculo, Etiqueta>(
            Vinculo::COL_PRODUTO_ID,
            Vinculo::COL_ETIQUETA_ID,
            |p, e| p.etiquetas = e,
            Preload::new().belongs_to::<Pais>(Etiqueta::COL_PAIS_ID, |e, pais| e.pais = pais),
        );
    Preload::<Categoria>::new().has_many_with(
        Produto::COL_CATEGORIA_ID,
        |c, produtos| c.produtos = produtos,
        produtos,
    )
}

#[tokio::test]
async fn tree_loads_four_levels_and_two_branches_in_batches() -> Result<()> {
    let plan = plano();
    for dialect in [Dialect::Postgres, Dialect::Oracle] {
        let db = Mock::new(dialect);
        db.numbers(&[[2], [1], [3]]);
        db.answer(vec![
            vec![10_i64.into(), 1_i64.into(), 7_i64.into()],
            vec![11_i64.into(), 2_i64.into(), 7_i64.into()],
            vec![12_i64.into(), 2_i64.into(), Value::Null(Kind::I64)],
        ]);
        db.answer(vec![vec![7_i64.into(), Value::Null(Kind::Timestamp)]]);
        db.numbers(&[[20, 7, 42]]);
        db.numbers(&[[42]]);
        db.numbers(&[[10, 9], [10, 9], [11, 9], [11, 8]]);
        db.numbers(&[[8, 100], [9, 100]]);
        db.numbers(&[[100]]);

        let result = Query::<Categoria>::new(&db)
            .limit(3)
            .preload(plan.clone())
            .find()
            .await?;
        assert_eq!(result[0].produtos.len(), 2);
        assert_eq!(result[1].produtos.len(), 1);
        assert!(result[2].produtos.is_empty());
        let primeiro = &result[0].produtos[0];
        let segundo = &result[1].produtos[0];
        for p in [primeiro, segundo] {
            let m = p.marca.as_ref().unwrap();
            assert!(m.lida);
            assert_eq!(m.perfil.as_ref().unwrap().pais.as_ref().unwrap().id, 42);
            assert_eq!(p.etiquetas[0].pais.as_ref().unwrap().id, 100);
        }
        assert_eq!(primeiro.etiquetas.len(), 2);
        assert_eq!(primeiro.etiquetas[0].id, 8);
        assert_eq!(segundo.etiquetas.len(), 1);
        assert!(result[0].produtos[1].marca.is_none());
        assert!(result[0].produtos[1].etiquetas.is_empty());

        let calls = db.calls.lock().unwrap();
        assert_eq!(calls.len(), 8);
        assert_eq!(
            calls[1].params,
            [Value::I64(2), Value::I64(1), Value::I64(3)]
        );
        assert_eq!(calls[2].params, [Value::I64(7)]);
        assert!(calls[2].sql.contains("excluida_em IS NULL"));
        assert!(calls[5].sql.contains("removido_em IS NULL"));
        assert_eq!(calls[6].params.len(), 2);
        assert_eq!(calls[7].params, [Value::I64(100)]);
        assert!(
            calls[1..]
                .iter()
                .all(|s| s.sql.contains(&dialect.placeholder(1)))
        );
    }
    Ok(())
}

#[tokio::test]
async fn apply_batches_owners_before_loading_shared_children() -> Result<()> {
    let db = Mock::new(Dialect::Oracle);
    let plan = Preload::<Categoria>::new().has_many_with::<Produto>(
        "categoria_id",
        |c, ps| c.produtos = ps,
        Preload::new().belongs_to::<Marca>("marca_id", |p, m| p.marca = m),
    );
    plan.apply(&db, &mut []).await?;
    let mut categorias: Vec<_> = (1..=1801)
        .map(|id| Categoria {
            id,
            produtos: vec![],
        })
        .collect();
    db.numbers(&[[10, 1, 7]]);
    db.numbers(&[[11, 901, 7]]);
    db.numbers(&[[12, 1801, 7]]);
    db.answer(vec![vec![7_i64.into(), Value::Null(Kind::Timestamp)]]);
    plan.apply(&db, &mut categorias).await?;
    for i in [0, 900, 1800] {
        assert_eq!(categorias[i].produtos[0].marca.as_ref().unwrap().id, 7);
    }
    let calls = db.calls.lock().unwrap();
    assert_eq!(
        calls.iter().map(|s| s.params.len()).collect::<Vec<_>>(),
        [900, 900, 1, 1]
    );
    Ok(())
}

#[tokio::test]
async fn empty_branch_stops_and_nested_errors_propagate() -> Result<()> {
    let db = Mock::new(Dialect::Postgres);
    db.numbers(&[[1]]);
    db.answer(vec![]);
    let result = Query::<Categoria>::new(&db)
        .preload(plano())
        .get(1)
        .await?
        .unwrap();
    assert!(result.produtos.is_empty());
    assert_eq!(db.calls.lock().unwrap().len(), 2);

    db.numbers(&[[1]]);
    db.numbers(&[[10, 1, 7]]);
    let invalid = Preload::<Categoria>::new().has_many_with::<Produto>(
        "categoria_id",
        |c, ps| c.produtos = ps,
        Preload::new().belongs_to::<Marca>("ausente", |p, m| p.marca = m),
    );
    let error = Query::<Categoria>::new(&db).preload(invalid).first().await;
    assert!(matches!(error, Err(Error::Relation(_))));
    assert_eq!(db.calls.lock().unwrap().len(), 4);
    Ok(())
}

#[tokio::test]
async fn invalid_cardinality_stops_before_next_query() {
    let db = Mock::new(Dialect::Oracle);
    db.answer(vec![vec![7_i64.into(), Value::Null(Kind::Timestamp)]]);
    db.numbers(&[[70, 7, 42], [71, 7, 45]]);
    let error = Query::<Marca>::new(&db)
        .preload(Preload::new().has_one_with::<Perfil>(
            "marca_id",
            |m, perfil| m.perfil = perfil,
            Preload::new().belongs_to::<Pais>("pais_id", |p, pais| p.pais = pais),
        ))
        .find()
        .await;
    assert!(matches!(error, Err(Error::Relation(_))));
    assert_eq!(db.calls.lock().unwrap().len(), 2);
}
