//! Mapeamento de colunas testável sem conexão com um servidor.
use arara_orm::{Error, Kind, Model, Value};

#[derive(Model, Debug, PartialEq)]
#[arara(table = "vendas.produtos")]
struct Produto {
    #[arara(skip)]
    categorias: Vec<String>,
    #[arara(column = "descricao")]
    nome: String,
    #[arara(primary_key, generated, column = "produto_id")]
    codigo: i64,
    nota: Option<String>,
    estoque: i32,
}

#[test]
fn generated_key_and_skipped_fields_preserve_column_positions() {
    let produto = Produto {
        categorias: vec!["livros".into()],
        nome: "Histórias d'água".into(),
        codigo: 25,
        nota: None,
        estoque: 3,
    };
    assert_eq!(Produto::TABLE, "vendas.produtos");
    assert_eq!(Produto::COL_CODIGO, "produto_id");
    assert_eq!(Produto::COL_NOME, "descricao");
    assert_eq!((Produto::PRIMARY_KEY, Produto::GENERATED), (1, true));
    let shape = Produto::COLUMNS
        .iter()
        .map(|c| (c.name, c.kind, c.nullable))
        .collect::<Vec<_>>();
    assert_eq!(
        shape,
        [
            ("descricao", Kind::Text, false),
            ("produto_id", Kind::I64, false),
            ("nota", Kind::Text, true),
            ("estoque", Kind::I32, false),
        ]
    );
    let row = produto.values();
    assert_eq!(
        row,
        [
            Value::Text(produto.nome.clone()),
            Value::I64(produto.codigo),
            Value::Null(Kind::Text),
            Value::I32(produto.estoque),
        ]
    );
    assert_eq!(
        Produto::from_row(&row).unwrap(),
        Produto {
            categorias: vec![],
            ..produto
        }
    );
}

#[test]
fn decode_rejects_missing_extra_and_wrong_columns() {
    let mut row = vec![
        Value::Text("Livro".into()),
        Value::I64(1),
        Value::Text("novo".into()),
        Value::I32(3),
    ];
    assert_eq!(
        Produto::from_row(&row).unwrap().nota.as_deref(),
        Some("novo")
    );
    assert!(matches!(Produto::from_row(&row[..3]), Err(Error::Decode)));
    row.push(Value::Bool(false));
    assert!(matches!(Produto::from_row(&row), Err(Error::Decode)));
    row.pop();
    row[0] = Value::Null(Kind::Text);
    assert!(Produto::from_row(&row).is_err());
    row[0] = Value::Bool(true);
    assert!(Produto::from_row(&row).is_err());
}

// Simula o reexport do framework sem carregá-lo como dependência do ORM.
mod web {
    pub use arara_orm as orm;
}

#[derive(web::orm::Model)]
#[arara(table = "eventos", crate_path = "web::orm")]
struct Evento {
    #[arara(column = "tipo")]
    r#type: String,
    id: i64,
}

#[test]
fn reexport_raw_identifier_and_implicit_id() {
    let reg = Evento::from_row(&[Value::Text("venda".into()), Value::I64(7)]).unwrap();
    assert_eq!((Evento::PRIMARY_KEY, Evento::GENERATED), (1, false));
    assert_eq!(Evento::COL_TYPE, "tipo");
    assert_eq!(reg.r#type, "venda");
    assert_eq!(reg.id, 7);
}

#[derive(Model)]
#[arara(table = "imports")]
struct Importacao {
    id: i64,
    #[arara(primary_key)]
    referencia: String,
}

#[test]
fn explicit_key_overrides_convention() {
    assert_eq!(Importacao::PRIMARY_KEY, 1);
    assert_eq!(
        Importacao::COLUMNS[Importacao::PRIMARY_KEY].name,
        "referencia"
    );
}

#[derive(Model, Debug, PartialEq)]
#[arara(table = "medidas")]
struct Medida {
    id: i64,
    montante: arara_orm::Decimal,
    instante: arara_orm::NaiveDateTime,
    ativo: bool,
    peso: f64,
    binario: Vec<u8>,
    comentario: Option<String>,
}

#[test]
fn values_roundtrip_without_json_or_precision_loss() {
    let medida = Medida {
        id: i64::MAX,
        montante: "123456789012345678.9012345678".parse().unwrap(),
        instante: "2026-12-19T12:00:00.123456".parse().unwrap(),
        ativo: true,
        peso: 0.125,
        binario: vec![0, 128, 255],
        comentario: None,
    };
    let mut row = medida.values();
    assert_eq!(Medida::from_row(&row).unwrap(), medida);
    row[6] = Value::Null(Kind::Bytes);
    assert!(matches!(Medida::from_row(&row), Err(Error::Decode)));
}
