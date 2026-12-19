//! Gera código somente a partir de metadados. Nenhum dado da tabela é lido.
#![forbid(unsafe_code)]

use arara_orm::{Database, Dialect, Executor, Kind, Statement, Value};
use std::{
    collections::{BTreeMap, HashSet},
    env,
    fmt::Write,
    process::ExitCode,
};

const HELP: &str = "Uso: arara-model <postgres|oracle> [esquema.]tabela [--name Modelo] [--arara]
                   [--uuid coluna] [--bool coluna] [--json coluna]
Exemplo: arara-model postgres public.livros --name Livro
--arara usa o caminho arara::orm. As opções de coluna só se aplicam ao Oracle.
O código Rust sai em stdout. O processo usa as variáveis de conexão ARARA_*.";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Debug)]
struct Options {
    dialect: Dialect,
    table: String,
    name: String,
    web: bool,
    overrides: BTreeMap<String, String>,
}

const RUST_WORDS: &str = "as async await break const continue crate dyn else enum extern false fn for gen if impl in let loop match mod move mut pub ref return self static struct super trait true type unsafe use where while abstract become box do final macro override priv try typeof unsized virtual yield union safe raw macro_rules yeet";

fn simple(s: &str) -> bool {
    s.len() <= 63
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

// O ORM usa identificadores sem aspas. PostgreSQL informa a categoria das
// palavras no próprio catálogo. V$RESERVED_WORDS exigiria privilégios extras.
fn oracle_reserved(s: &str) -> bool {
    const WORDS: &str = "access add all alter and any as asc audit between by char check cluster column column_value comment compress connect create current date decimal default delete desc distinct drop else exclusive exists file float for from grant group having identified immediate in increment index initial insert integer intersect into is level like lock long maxextents minus mlslabel mode modify nested_table_id noaudit nocompress not nowait null number of offline on online option or order pctfree prior public raw rename resource revoke row rowid rownum rows select session set share size smallint start successful synonym sysdate table then to trigger uid union unique update user validate values varchar varchar2 view whenever where with";
    WORDS.split_ascii_whitespace().any(|k| k == s)
}

fn options(args: &[String]) -> Result<Options> {
    let [driver, raw, rest @ ..] = args else {
        return Err(HELP.into());
    };
    let dialect = match driver.as_str() {
        "postgres" => Dialect::Postgres,
        "oracle" => Dialect::Oracle,
        _ => return Err(HELP.into()),
    };
    let table = raw.to_ascii_lowercase();
    if table.split('.').count() > 2
        || table
            .split('.')
            .any(|s| !simple(s) || (dialect == Dialect::Oracle && oracle_reserved(s)))
    {
        return Err("use tabela ou esquema.tabela com nomes SQL simples".into());
    }
    let mut web = false;
    let mut rename = None;
    let mut overrides = BTreeMap::new();
    let mut iter = rest.iter();
    while let Some(key) = iter.next() {
        match key.as_str() {
            "--arara" if !web => web = true,
            "--name" if rename.is_none() => {
                let name = iter.next().ok_or(HELP)?;
                if !simple(name)
                    || !name.as_bytes()[0].is_ascii_uppercase()
                    || name.contains('_')
                    || matches!(name.as_str(), "Self" | "Option" | "Vec" | "String")
                {
                    return Err(
                        "--name exige nome Rust em PascalCase sem colisão com os tipos do modelo"
                            .into(),
                    );
                }
                rename = Some(name.clone());
            }
            "--uuid" | "--bool" | "--json" if dialect == Dialect::Oracle => {
                let name = iter.next().ok_or(HELP)?.to_ascii_lowercase();
                if !simple(&name) || overrides.insert(name, key.clone()).is_some() {
                    return Err("opção de coluna inválida ou repetida".into());
                }
            }
            _ => return Err(HELP.into()),
        }
    }
    let name = rename.unwrap_or_else(|| {
        let mut result = String::new();
        let base = table.rsplit('.').next().unwrap();
        for word in base.split('_').filter(|s| !s.is_empty()) {
            result.push(word.as_bytes()[0].to_ascii_uppercase() as char);
            result.push_str(&word[1..]);
        }
        if matches!(result.as_str(), "Self" | "Option" | "String" | "Vec") {
            result.push_str("Model");
        }
        result
    });
    Ok(Options {
        dialect,
        table,
        name,
        web,
        overrides,
    })
}

const POSTGRES: &str = r#"
SELECT a.attname::text,
   CASE WHEN ty.typnamespace='pg_catalog'::regnamespace THEN
     CASE WHEN ty.typname='numeric' THEN pg_catalog.format_type(a.atttypid,a.atttypmod)
          ELSE ty.typname::text END
   ELSE 'tipo externo' END,
   NOT a.attnotnull,
   EXISTS (SELECT 1 FROM pg_catalog.pg_constraint k
           WHERE k.conrelid=t.oid AND k.contype='p' AND a.attnum = ANY(k.conkey)),
   a.attidentity <> '' OR pg_catalog.pg_get_serial_sequence(
      pg_catalog.format('%I.%I',n.nspname,t.relname), a.attname::text) IS NOT NULL,
   a.attgenerated='' AND NOT EXISTS (
      SELECT 1 FROM pg_catalog.pg_get_keywords() k WHERE k.catcode='R'
      AND k.word IN (n.nspname::text,t.relname::text,a.attname::text))
FROM pg_catalog.pg_class t
JOIN pg_catalog.pg_namespace n ON n.oid=t.relnamespace
JOIN pg_catalog.pg_attribute a ON a.attrelid=t.oid
JOIN pg_catalog.pg_type ty ON ty.oid=a.atttypid
WHERE t.relname::text=$1 AND t.relkind IN ('r','p') AND t.relpersistence<>'t'
  AND (($2::text IS NULL AND pg_catalog.pg_table_is_visible(t.oid)) OR n.nspname::text=$2)
  AND a.attnum>0 AND NOT a.attisdropped
ORDER BY a.attnum"#;

const ORACLE: &str = r#"
SELECT c.column_name,
   CASE WHEN c.data_type='VARCHAR2' AND c.data_length=4000 AND EXISTS (
              SELECT 1 FROM sys.all_constraints k
              WHERE k.owner=c.owner AND k.table_name=c.table_name AND k.constraint_type='C'
                AND k.status='ENABLED' AND k.validated='VALIDATED'
                AND UPPER(REGEXP_REPLACE(k.search_condition_vc, '[[:space:]"()]')) =
                    c.column_name || 'ISJSONSTRICTOR' || c.column_name || '=''NULL'''
        ) THEN 'JSON_TEXT'
        WHEN c.data_type='NUMBER' AND c.data_precision=1 AND c.data_scale=0 AND EXISTS (
              SELECT 1 FROM sys.all_constraints k
              WHERE k.owner=c.owner AND k.table_name=c.table_name AND k.constraint_type='C'
                AND k.status='ENABLED' AND k.validated='VALIDATED'
                AND UPPER(REGEXP_REPLACE(k.search_condition_vc, '[[:space:]"()]')) =
                    c.column_name || 'IN0,1'
        ) THEN 'BOOL_NUMBER'
        WHEN c.data_type='NUMBER' AND c.data_precision IS NOT NULL
        THEN 'NUMBER('||TO_CHAR(c.data_precision,'FM99')||','||TO_CHAR(c.data_scale,'FM999')||')'
        WHEN c.data_type='RAW' THEN 'RAW('||TO_CHAR(c.data_length,'FM99999')||')'
        ELSE c.data_type END,
   CASE WHEN c.nullable='Y' THEN 1 ELSE 0 END,
   CASE WHEN EXISTS (
        SELECT 1 FROM sys.all_constraints k
        JOIN sys.all_cons_columns x ON x.owner=k.owner AND x.constraint_name=k.constraint_name
            AND x.table_name=k.table_name
        WHERE k.constraint_type='P' AND k.owner=c.owner AND k.table_name=c.table_name
          AND x.column_name=c.column_name AND k.status='ENABLED' AND k.validated='VALIDATED'
   ) THEN 1 ELSE 0 END,
   CASE WHEN c.identity_column='YES' THEN 1 ELSE 0 END,
   CASE WHEN c.virtual_column='NO' THEN 1 ELSE 0 END
FROM sys.all_tab_cols c
JOIN sys.all_tables t ON t.owner=c.owner AND t.table_name=c.table_name
WHERE c.table_name=:1 AND c.owner=NVL(:2,SYS_CONTEXT('USERENV','CURRENT_SCHEMA'))
  AND t.temporary='N' AND c.hidden_column='NO'
  AND NOT EXISTS (SELECT 1 FROM sys.all_mviews m WHERE m.owner=c.owner AND m.mview_name=c.table_name)
ORDER BY c.column_id"#;

fn catalog(opts: &Options) -> Statement {
    let (sql, table) = match opts.dialect {
        Dialect::Postgres => (POSTGRES, opts.table.clone()),
        Dialect::Oracle => (ORACLE, opts.table.to_ascii_uppercase()),
    };
    let (owner, base) = match table.split_once('.') {
        Some((schema, base)) => (Some(schema.to_owned()), base),
        None => (None, table.as_str()),
    };
    Statement::new(
        sql.to_owned(),
        vec![base.into(), owner.into()],
        vec![
            Kind::Text,
            Kind::Text,
            Kind::Bool,
            Kind::Bool,
            Kind::Bool,
            Kind::Bool,
        ],
    )
}

struct Column<'a> {
    name: String,
    ty: &'a str,
    nullable: bool,
    primary: bool,
    generated: bool,
}
fn decode(dialect: Dialect, row: &[Value]) -> Result<Column<'_>> {
    let [
        Value::Text(raw),
        Value::Text(ty),
        Value::Bool(nullable),
        Value::Bool(primary),
        Value::Bool(generated),
        Value::Bool(writable),
    ] = row
    else {
        return Err("estrutura de metadados inesperada".into());
    };
    let name = raw.to_ascii_lowercase();
    let ordinary = match dialect {
        Dialect::Postgres => raw == &name,
        Dialect::Oracle => raw == &name.to_ascii_uppercase() && !oracle_reserved(&name),
    };
    if !simple(&name) || !ordinary || !writable {
        return Err(format!(
            "coluna virtual, reservada ou incompatível com SQL sem aspas: {raw:?}"
        )
        .into());
    }
    Ok(Column {
        name,
        ty,
        nullable: *nullable,
        primary: *primary,
        generated: *generated,
    })
}

fn number(ty: &str) -> Option<(u32, u32)> {
    let pair = ty
        .strip_prefix("numeric(")
        .or_else(|| ty.strip_prefix("NUMBER("))?
        .strip_suffix(')')?;
    let (p, s) = pair.split_once(',')?;
    Some((p.parse().ok()?, s.parse().ok()?))
}

fn rust_type(c: &Column<'_>, dialect: Dialect, override_ty: Option<&str>) -> Result<&'static str> {
    let map = match (dialect, c.ty, override_ty) {
        (Dialect::Oracle, "RAW(16)", Some("--uuid")) => "Uuid",
        (Dialect::Oracle, "BOOL_NUMBER", None | Some("--bool"))
        | (Dialect::Oracle, "NUMBER(1,0)", Some("--bool")) => "bool",
        (Dialect::Oracle, "JSON_TEXT", None | Some("--json"))
        | (Dialect::Oracle, "VARCHAR2", Some("--json")) => "Json",
        (_, _, Some(flag)) => return Err(format!("{flag} incompatível com {}", c.name).into()),
        (Dialect::Oracle, "NUMBER", None) if c.generated => "i64",
        (Dialect::Oracle, ty, None) if matches!(number(ty), Some((1..=19, 0))) => {
            if !c.generated && matches!(number(ty), Some((1..=9, 0))) {
                "i32"
            } else {
                "i64"
            }
        }
        (
            Dialect::Oracle,
            "DATE" | "TIMESTAMP(0)" | "TIMESTAMP(1)" | "TIMESTAMP(2)" | "TIMESTAMP(3)"
            | "TIMESTAMP(4)" | "TIMESTAMP(5)" | "TIMESTAMP(6)",
            None,
        )
        | (Dialect::Postgres, "timestamp", None) => "NaiveDateTime",
        (Dialect::Oracle, "VARCHAR2", None) | (Dialect::Postgres, "text" | "varchar", None) => {
            "String"
        }
        (Dialect::Oracle, "BINARY_DOUBLE", None) | (Dialect::Postgres, "float8", None) => "f64",
        (Dialect::Oracle, ty, None) if ty.starts_with("RAW(") => "Vec<u8>",
        (Dialect::Postgres, "bytea", None) => "Vec<u8>",
        (Dialect::Postgres, "bool", None) => "bool",
        (Dialect::Postgres, "int4", None) => "i32",
        (Dialect::Postgres, "int8", None) => "i64",
        (Dialect::Postgres, "uuid", None) => "Uuid",
        (Dialect::Postgres, "jsonb", None) => "Json",
        (_, ty, None)
            if matches!(ty, "NUMBER" | "numeric")
                || matches!(number(ty), Some((1..=28, 0..=28))) =>
        {
            "Decimal"
        }
        _ => return Err(format!("tipo sem mapeamento seguro em {}: {:?}", c.name, c.ty).into()),
    };
    if c.primary && (c.nullable || map == "Json") {
        return Err("chave primária anulável ou JSON não suportada".into());
    }
    if c.generated && (!c.primary || map != "i64") {
        return Err(format!(
            "{} tem geração automática fora de uma chave i64. Revise o modelo manualmente",
            c.name
        )
        .into());
    }
    Ok(map)
}

fn render(opts: &Options, rows: &[Vec<Value>]) -> Result<String> {
    if rows.is_empty() {
        return Err("tabela ausente ou sem metadados visíveis".into());
    }
    let cols = rows
        .iter()
        .map(|r| decode(opts.dialect, r))
        .collect::<Result<Vec<_>>>()?;
    if cols.iter().filter(|c| c.primary).count() != 1 {
        return Err("o ORM exige exatamente uma coluna de chave primária".into());
    }
    let mut fields = cols.iter().map(|c| c.name.clone()).collect::<HashSet<_>>();
    if fields.len() != cols.len() || !opts.overrides.keys().all(|k| fields.contains(k)) {
        return Err("coluna duplicada ou indicada nas opções mas ausente do catálogo".into());
    }
    let module = if opts.web { "arara::orm" } else { "arara_orm" };
    let mut out = String::new();
    writeln!(out, "#[derive(Clone, {module}::Model)]")?;
    write!(out, "#[arara(table = \"{}\"", opts.table)?;
    if opts.web {
        write!(out, ", crate_path = \"arara::orm\"")?;
    }
    writeln!(out, ")]\npub struct {} {{", opts.name)?;
    for c in cols {
        let ty = rust_type(
            &c,
            opts.dialect,
            opts.overrides.get(&c.name).map(String::as_str),
        )?;
        let mut name = c.name.clone();
        let mut attrs = vec![];
        if RUST_WORDS.split_ascii_whitespace().any(|s| s == name) {
            loop {
                name.push('_');
                if fields.insert(name.clone()) {
                    break;
                }
            }
            attrs.push(format!("column = \"{}\"", c.name));
        }
        if c.primary {
            attrs.push("primary_key".to_owned());
        }
        if c.generated {
            attrs.push("generated".to_owned());
        }
        if c.ty == "NUMBER" || c.ty == "NUMBER(19,0)" || c.ty == "numeric" {
            writeln!(
                out,
                "    // Confira o intervalo e a escala no banco antes de usar {ty}."
            )?;
        }
        if !attrs.is_empty() {
            writeln!(out, "    #[arara({})]", attrs.join(", "))?;
        }
        let ty = if matches!(ty, "Uuid" | "Json" | "Decimal" | "NaiveDateTime") {
            format!("{module}::{ty}")
        } else {
            ty.to_owned()
        };
        let ty = if c.nullable {
            format!("Option<{ty}>")
        } else {
            ty
        };
        writeln!(out, "    pub {name}: {ty},")?;
    }
    writeln!(out, "}}")?;
    Ok(out)
}

async fn connect(dialect: Dialect) -> Result<Database> {
    match dialect {
        #[cfg(feature = "postgres")]
        Dialect::Postgres => Ok(Database::from_postgres(
            arara_orm::db::Postgres::from_env().await?,
        )),
        #[cfg(not(feature = "postgres"))]
        Dialect::Postgres => Err("recompile com a feature postgres".into()),
        #[cfg(feature = "oracle")]
        Dialect::Oracle => Ok(Database::from_oracle(
            arara_orm::db::Oracle::from_env().await?,
        )),
        #[cfg(not(feature = "oracle"))]
        Dialect::Oracle => Err("recompile com a feature oracle".into()),
    }
}

async fn generate(db: &Database, opts: &Options) -> Result<String> {
    let rows = db.run(catalog(opts)).await?.rows;
    render(opts, &rows)
}
async fn run() -> Result<()> {
    let args = env::args_os()
        .skip(1)
        .map(|s| s.into_string().map_err(|_| "argumento fora de UTF-8"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if args == ["--help"] || args == ["-h"] {
        println!("{HELP}");
        return Ok(());
    }
    let opts = options(&args)?;
    let db = connect(opts.dialect).await?;
    let source = generate(&db, &opts).await?;
    std::io::Write::write_all(&mut std::io::stdout().lock(), source.as_bytes())?;
    Ok(())
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("arara-model: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Options> {
        options(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }
    fn col(name: &str, ty: &str, nullable: bool, primary: bool, generated: bool) -> Vec<Value> {
        vec![
            name.into(),
            ty.into(),
            nullable.into(),
            primary.into(),
            generated.into(),
            true.into(),
        ]
    }

    #[test]
    fn catalog_sql_binds_table_and_schema() {
        let pg = catalog(&parse("postgres meu_app.livros").unwrap());
        assert_eq!(pg.params, ["livros".into(), "meu_app".into()]);
        assert!(!pg.sql.contains("meu_app"));
        let ora = catalog(&parse("oracle meu_app.livros").unwrap());
        assert_eq!(ora.params, ["LIVROS".into(), "MEU_APP".into()]);
        assert!(!ora.sql.contains("MEU_APP"));
        let plain = catalog(&parse("oracle livros").unwrap());
        assert_eq!(plain.params, ["LIVROS".into(), Value::Null(Kind::Text)]);
    }

    #[test]
    fn rejects_untrusted_identifiers_and_unknown_flags() {
        for input in [
            "postgres a.b.c",
            "oracle ..",
            "oracle select",
            "oracle a.t--",
            "postgres 0_livros",
            "postgres a.t;",
            "postgres a --name Self",
            "postgres a --name Code}",
            "postgres a --name Option",
            "oracle a --json dados --uuid dados",
            "postgres a --uuid c",
            "oracle a --bool",
            "postgres t --x",
        ] {
            assert!(parse(input).is_err(), "{input}");
        }
        let opt = parse("postgres exemplo").unwrap();
        let key = col("id", "int8", false, true, true);
        for name in ["Abc", "inject\"", "x.y", "a;b", "X"] {
            assert!(render(&opt, &[key.clone(), col(name, "text", false, false, false)]).is_err());
        }
    }

    #[test]
    fn postgres_renames_rust_keywords_and_detects_json_and_uuid() {
        let opt = parse("postgres a.pedido_item").unwrap();
        let text = render(
            &opt,
            &[
                col("codigo", "uuid", false, true, false),
                col("type", "jsonb", true, false, false),
                col("type_", "numeric(20,4)", false, false, false),
                col("gen", "int4", false, false, false),
            ],
        )
        .unwrap();
        for snippet in [
            "pub struct PedidoItem",
            "#[arara(primary_key)]",
            "pub codigo: arara_orm::Uuid",
            "column = \"type\"",
            "pub type__: Option<arara_orm::Json>",
            "pub type_: arara_orm::Decimal",
            "column = \"gen\"",
            "pub gen_: i32",
        ] {
            assert!(text.contains(snippet), "{snippet}");
        }
    }

    #[test]
    fn oracle_preserves_explicit_encodings() {
        let opts = parse(
            "oracle APP.ITENS --name Item --arara --uuid uuid_item --json dados --bool ativo",
        )
        .unwrap();
        let source = render(
            &opts,
            &[
                col("NUMERO", "NUMBER(19,0)", false, true, true),
                col("UUID_ITEM", "RAW(16)", true, false, false),
                col("DADOS", "VARCHAR2", true, false, false),
                col("ATIVO", "NUMBER(1,0)", false, false, false),
                col("ARQUIVO", "RAW(16)", true, false, false),
                col("DATA_CRIACAO", "DATE", false, false, false),
                col("TOTAL", "NUMBER(20,2)", true, false, false),
            ],
        )
        .unwrap();
        for snippet in [
            "arara::orm::Model",
            "table = \"app.itens\"",
            "crate_path = \"arara::orm\"",
            "pub struct Item",
            "#[arara(primary_key, generated)]",
            "pub numero: i64",
            "pub uuid_item: Option<arara::orm::Uuid>",
            "pub dados: Option<arara::orm::Json>",
            "pub arquivo: Option<Vec<u8>>",
            "pub ativo: bool",
            "pub data_criacao: arara::orm::NaiveDateTime",
            "pub total: Option<arara::orm::Decimal>",
        ] {
            assert!(source.contains(snippet), "{snippet}");
        }
        assert!(
            render(
                &parse("oracle a --uuid id").unwrap(),
                &[col("ID", "RAW(10)", false, true, false)]
            )
            .is_err()
        );
    }

    #[test]
    fn oracle_checks_are_not_inferred_from_width_alone() {
        let source = render(
            &parse("oracle t").unwrap(),
            &[
                col("CODIGO", "NUMBER(19,0)", false, true, false),
                col("DADOS", "JSON_TEXT", true, false, false),
                col("TEXTO", "VARCHAR2", false, false, false),
                col("ATIVO", "BOOL_NUMBER", false, false, false),
                col("QUANTIDADE", "NUMBER(1,0)", false, false, false),
            ],
        )
        .unwrap();
        for field in [
            "dados: Option<arara_orm::Json>",
            "texto: String",
            "ativo: bool",
            "quantidade: i32",
        ] {
            assert!(source.contains(field), "{field}");
        }
    }

    #[test]
    fn invalid_shapes_do_not_produce_partial_models() {
        let opts = parse("postgres t").unwrap();
        let key = col("id", "int8", false, true, true);
        let mut virtual_col = col("v", "int4", false, false, false);
        virtual_col[5] = Value::Bool(false);
        for rows in [
            vec![],
            vec![col("id", "int4", false, false, false)],
            vec![key.clone(), col("outra", "int8", false, true, false)],
            vec![key.clone(), virtual_col],
            vec![col("id", "int4", false, true, true)],
            vec![
                key.clone(),
                col("preco", "numeric(38,25)", false, false, false),
            ],
            vec![key.clone(), col("d", "timestamptz", false, false, false)],
            vec![key, col("ordem", "int8", false, false, true)],
        ] {
            assert!(render(&opts, &rows).is_err());
        }
    }

    #[cfg(any(feature = "postgres", feature = "oracle"))]
    async fn live(dialect: Dialect) -> Result<()> {
        assert_eq!(env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
        let db = connect(dialect).await?;
        let (create, opts) = match dialect {
            Dialect::Postgres => (
                "CREATE TABLE aorm_gen4 (codigo BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, nome VARCHAR(40) NOT NULL, preco NUMERIC(20,2), referencia UUID, dados JSONB, type VARCHAR(20))",
                parse("postgres public.aorm_gen4 --name Produto")?,
            ),
            Dialect::Oracle => (
                "CREATE TABLE aorm_gen4 (codigo NUMBER(19) GENERATED ALWAYS AS IDENTITY PRIMARY KEY, nome VARCHAR2(40 CHAR) NOT NULL, preco NUMBER(20,2), referencia RAW(16), dados VARCHAR2(4000 BYTE), type VARCHAR2(20 CHAR))",
                parse("oracle aorm_gen4 --name Produto --uuid referencia --json dados")?,
            ),
        };
        db.run(Statement::new(create, vec![], vec![])).await?;
        let result = generate(&db, &opts).await;
        db.run(Statement::new("DROP TABLE aorm_gen4", vec![], vec![]))
            .await?;
        let model = result?;
        for s in [
            "pub struct Produto",
            "primary_key, generated",
            "pub codigo: i64",
            "pub nome: String",
            "pub preco: Option<arara_orm::Decimal>",
            "pub referencia: Option<arara_orm::Uuid>",
            "pub dados: Option<arara_orm::Json>",
            "pub type_: Option<String>",
        ] {
            assert!(model.contains(s), "{s}\n{model}");
        }
        Ok(())
    }
    #[cfg(feature = "postgres")]
    #[tokio::test]
    #[ignore = "banco descartável e ARARA_ORM_TEST=1"]
    async fn postgres_model() -> Result<()> {
        live(Dialect::Postgres).await
    }

    #[cfg(feature = "oracle")]
    #[tokio::test]
    #[ignore = "Oracle Client, esquema descartável e ARARA_ORM_TEST=1"]
    async fn oracle_model() -> Result<()> {
        live(Dialect::Oracle).await
    }
}
