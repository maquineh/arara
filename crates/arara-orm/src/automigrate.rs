//! Sincronização aditiva de um modelo. Cada chamada executa, no máximo,
//! um CREATE TABLE ou ALTER TABLE ADD. Para mudanças destrutivas, conversões
//! de dados e alterações de restrições, use migrations explícitas.
use crate::{
    Column, Database, Dialect, Error, Executor, Kind, Model, Result, Schema, Statement,
    Transaction, Value,
};

/// SQL previsto por `plan_migration` ou aplicado por `auto_migrate`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Nome do modelo. Em um escopo de schema, o SQL usa o nome qualificado.
    pub table: &'static str,
    pub statements: Vec<String>,
}

impl Plan {
    /// Indica que não há alterações aditivas a fazer.
    pub fn is_empty(&self) -> bool {
        self.statements.is_empty()
    }
}

impl Database {
    /// Consulta o catálogo sem criar objetos nem alterar a tabela.
    pub async fn plan_migration<M: Model>(&self) -> Result<Plan> {
        inspect::<M>(self).await
    }

    /// Recalcula o plano e cria a tabela ou adiciona campos opcionais ausentes.
    /// Uma incompatibilidade no catálogo bloqueia a operação antes do DDL.
    /// Execute em uma etapa exclusiva de implantação. No Oracle o DDL faz
    /// commit implícito e a verificação posterior não pode desfazer a mudança.
    pub async fn auto_migrate<M: Model>(&self) -> Result<Plan> {
        self.transaction(apply::<M>).await
    }
}

impl Schema {
    /// Consulta apenas o catálogo do schema selecionado. O modelo deve ter nome simples.
    pub async fn plan_migration<M: Model>(&self) -> Result<Plan> {
        inspect::<M>(self).await
    }

    /// Executa o DDL aditivo no schema selecionado, que já deve existir.
    /// No Oracle, o DDL faz commit implícito como em [Database::auto_migrate].
    pub async fn auto_migrate<M: Model>(&self) -> Result<Plan> {
        self.transaction(apply::<M>).await
    }
}

async fn apply<M: Model>(tx: &Transaction) -> Result<Plan> {
    if tx.dialect() == Dialect::Postgres {
        // A mesma chave transacional do migrador de scripts.
        tx.run(Statement::new(
            "SELECT 1::bigint FROM pg_catalog.pg_advisory_xact_lock(619974520125::bigint)",
            vec![],
            vec![Kind::I64],
        ))
        .await?;
    }
    let plan = inspect::<M>(tx).await?;
    for sql in &plan.statements {
        tx.run(Statement::new(sql, vec![], vec![])).await?;
    }
    if !plan.is_empty() && !inspect::<M>(tx).await?.is_empty() {
        return Err(Error::Migration(format!(
            "catálogo divergente após DDL em {}",
            M::TABLE
        )));
    }
    Ok(plan)
}

// As consultas usam o nome físico do banco, inclusive para esquemas explícitos.
// Apenas tabelas comuns são elegíveis. No PostgreSQL recuse uma tabela não
// qualificada localizada em outro esquema do search_path e tabelas com herança.
const POSTGRES_COLUMNS: &str = r#"
SELECT a.attname::text,
       CASE WHEN a.atttypid = 'pg_catalog.timestamp'::regtype
                 AND a.atttypmod NOT IN (-1, 6) THEN 'timestamp (precisão divergente)'
            ELSE pg_catalog.format_type(a.atttypid, NULL) END,
       NOT a.attnotnull, a.attidentity <> '',
       EXISTS (SELECT 1 FROM pg_catalog.pg_constraint k
               WHERE k.conrelid = t.oid AND k.contype = 'p' AND a.attnum = ANY(k.conkey)),
       a.attgenerated = '',
       t.relkind = 'r' AND t.relpersistence <> 't'
          AND (position('.' IN $1::text) > 0 OR n.nspname = current_schema)
          AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_inherits i
                          WHERE i.inhparent = t.oid OR i.inhrelid = t.oid)
FROM pg_catalog.pg_class t
JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace
JOIN pg_catalog.pg_attribute a ON a.attrelid = t.oid
WHERE t.oid = pg_catalog.to_regclass($1::text)
  AND a.attnum > 0 AND NOT a.attisdropped"#;

// Oracle informa os booleanos como inteiros 0/1. Não consultamos DATA_DEFAULT,
// que é LONG. A identidade vem do metadado próprio da coluna.
const ORACLE_COLUMNS: &str = r#"
SELECT c.column_name,
       CASE WHEN c.data_type = 'NUMBER' AND c.data_scale = 0
                 AND c.data_precision IN (1, 10, 19)
            THEN 'NUMBER(' || TO_CHAR(c.data_precision, 'FM99') || ')'
            WHEN c.data_type = 'RAW' AND c.data_length = 16 THEN 'RAW(16)'
            WHEN c.data_type = 'VARCHAR2' AND c.data_length = 4000 AND EXISTS (
                SELECT 1 FROM sys.all_constraints k
                WHERE k.owner = c.owner AND k.table_name = c.table_name
                  AND k.constraint_type = 'C' AND k.status = 'ENABLED' AND k.validated = 'VALIDATED'
                  AND UPPER(REGEXP_REPLACE(k.search_condition_vc, '[[:space:]"()]')) =
                      c.column_name || 'ISJSONSTRICTOR' || c.column_name || '=''NULL'''
            ) THEN 'JSON_TEXT'
            ELSE c.data_type END,
       CASE WHEN c.nullable = 'Y' THEN 1 ELSE 0 END,
       CASE WHEN c.identity_column = 'YES' THEN 1 ELSE 0 END,
       CASE WHEN EXISTS (
           SELECT 1 FROM sys.all_constraints k
           JOIN sys.all_cons_columns x ON x.owner = k.owner
               AND x.constraint_name = k.constraint_name AND x.table_name = k.table_name
           WHERE k.owner = c.owner AND k.table_name = c.table_name
             AND x.column_name = c.column_name AND k.constraint_type = 'P'
             AND k.status = 'ENABLED' AND k.validated = 'VALIDATED'
       ) THEN 1 ELSE 0 END,
       CASE WHEN c.virtual_column = 'NO' THEN 1 ELSE 0 END,
       CASE WHEN EXISTS (
           SELECT 1 FROM sys.all_tables t WHERE t.owner = c.owner
             AND t.table_name = c.table_name AND t.temporary = 'N'
       ) AND NOT EXISTS (
           SELECT 1 FROM sys.all_mviews m WHERE m.owner = c.owner
             AND m.mview_name = c.table_name
       ) THEN 1 ELSE 0 END
FROM sys.all_tab_cols c
WHERE c.hidden_column = 'NO' AND c.table_name = :1 AND c.owner = "#;

fn catalog(dialect: Dialect, table: &str) -> Statement {
    let columns = vec![
        Kind::Text,
        Kind::Text,
        Kind::Bool,
        Kind::Bool,
        Kind::Bool,
        Kind::Bool,
        Kind::Bool,
    ];
    match dialect {
        Dialect::Postgres => Statement::new(POSTGRES_COLUMNS, vec![table.into()], columns),
        Dialect::Oracle => {
            let (owner, params) = match table.split_once('.') {
                Some((schema, name)) => (
                    ":2",
                    vec![
                        name.to_ascii_uppercase().into(),
                        schema.to_ascii_uppercase().into(),
                    ],
                ),
                None => (
                    "SYS_CONTEXT('USERENV','CURRENT_SCHEMA')",
                    vec![table.to_ascii_uppercase().into()],
                ),
            };
            Statement::new(format!("{ORACLE_COLUMNS}{owner}"), params, columns)
        }
    }
}

async fn inspect<M: Model>(db: &dyn Executor) -> Result<Plan> {
    let table = crate::query::table::<M>(db)?;
    let rows = db.run(catalog(db.dialect(), &table)).await?.rows;
    plan::<M>(db.dialect(), &table, &rows)
}

struct Existing<'a> {
    name: &'a str,
    sql_type: &'a str,
    nullable: bool,
    identity: bool,
    primary: bool,
    writable: bool,
}

fn decode(row: &[Value]) -> Result<Existing<'_>> {
    let [
        Value::Text(name),
        Value::Text(sql_type),
        Value::Bool(nullable),
        Value::Bool(identity),
        Value::Bool(primary),
        Value::Bool(writable),
        Value::Bool(ordinary),
    ] = row
    else {
        return Err(Error::Decode);
    };
    if !ordinary {
        return Err(Error::Migration(
            "AutoMigrate exige uma tabela comum em esquema explícito ou no esquema atual".into(),
        ));
    }
    Ok(Existing {
        name,
        sql_type,
        nullable: *nullable,
        identity: *identity,
        primary: *primary,
        writable: *writable,
    })
}

fn sql_type(dialect: Dialect, kind: Kind) -> &'static str {
    match (dialect, kind) {
        (Dialect::Postgres, Kind::I64) => "BIGINT",
        (Dialect::Postgres, Kind::I32) => "INTEGER",
        (Dialect::Postgres, Kind::Bool) => "BOOLEAN",
        (Dialect::Postgres, Kind::Text) => "TEXT",
        (Dialect::Postgres, Kind::Bytes) => "BYTEA",
        (Dialect::Postgres, Kind::Uuid) => "UUID",
        (Dialect::Postgres, Kind::Json) => "JSONB",
        (Dialect::Postgres, Kind::Decimal) => "NUMERIC",
        (Dialect::Postgres, Kind::F64) => "DOUBLE PRECISION",
        (Dialect::Oracle, Kind::I64) => "NUMBER(19)",
        (Dialect::Oracle, Kind::I32) => "NUMBER(10)",
        (Dialect::Oracle, Kind::Bool) => "NUMBER(1)",
        (Dialect::Oracle, Kind::Text) => "VARCHAR2(1000 CHAR)",
        (Dialect::Oracle, Kind::Bytes) => "RAW(2000)",
        (Dialect::Oracle, Kind::Uuid) => "RAW(16)",
        (Dialect::Oracle, Kind::Json) => "VARCHAR2(4000 BYTE)",
        (Dialect::Oracle, Kind::Decimal) => "NUMBER",
        (Dialect::Oracle, Kind::F64) => "BINARY_DOUBLE",
        (_, Kind::Timestamp) => "TIMESTAMP(6)",
    }
}

fn compatible(dialect: Dialect, kind: Kind, actual: &str) -> bool {
    match (dialect, kind) {
        (Dialect::Postgres, Kind::Text) => matches!(actual, "text" | "character varying"),
        (Dialect::Postgres, Kind::Timestamp) => actual == "timestamp without time zone",
        (Dialect::Oracle, Kind::Text) => actual == "VARCHAR2",
        (Dialect::Oracle, Kind::Bytes) => matches!(actual, "RAW" | "RAW(16)"),
        (Dialect::Oracle, Kind::Json) => actual == "JSON_TEXT",
        _ => sql_type(dialect, kind).eq_ignore_ascii_case(actual),
    }
}

fn definition<M: Model>(dialect: Dialect, index: usize, c: &Column) -> String {
    let mut sql = format!("{} {}", c.name, sql_type(dialect, c.kind));
    if index == M::PRIMARY_KEY {
        if M::GENERATED {
            sql.push_str(" GENERATED ALWAYS AS IDENTITY");
        }
        sql.push_str(" PRIMARY KEY");
    } else if !c.nullable {
        sql.push_str(" NOT NULL");
    }
    if dialect == Dialect::Oracle {
        let name = c.name;
        match c.kind {
            Kind::Bool => sql.push_str(&format!(" CHECK ({name} IN (0, 1))")),
            Kind::Uuid => sql.push_str(&format!(" CHECK (LENGTH(RAWTOHEX({name})) = 32)")),
            Kind::Json => sql.push_str(&format!(
                " CHECK ({name} IS JSON STRICT OR {name} = 'null')"
            )),
            _ => {}
        }
    }
    sql
}

fn plan<M: Model>(dialect: Dialect, table: &str, rows: &[Vec<Value>]) -> Result<Plan> {
    if rows.is_empty() {
        let defs: Vec<_> = M::COLUMNS
            .iter()
            .enumerate()
            .map(|(i, c)| definition::<M>(dialect, i, c))
            .collect();
        return Ok(Plan {
            table: M::TABLE,
            statements: vec![format!("CREATE TABLE {table} ({})", defs.join(", "))],
        });
    }
    let existing: Vec<_> = rows.iter().map(|row| decode(row)).collect::<Result<_>>()?;
    if existing.iter().filter(|col| col.primary).count() != 1 {
        return Err(Error::Migration(format!(
            "{table} exige uma chave primária simples"
        )));
    }
    let mut additions = vec![];
    for (i, c) in M::COLUMNS.iter().enumerate() {
        let name = match dialect {
            Dialect::Postgres => c.name.to_ascii_lowercase(),
            Dialect::Oracle => c.name.to_ascii_uppercase(),
        };
        let Some(found) = existing.iter().find(|col| col.name == name) else {
            if existing
                .iter()
                .any(|col| col.name.eq_ignore_ascii_case(&name))
            {
                return Err(Error::Migration(format!(
                    "{table}.{name} exige identificador delimitado"
                )));
            }
            if !c.nullable {
                return Err(Error::Migration(format!(
                    "coluna obrigatória ausente em {table}.{name}. Use uma migration explícita para preencher os dados"
                )));
            }
            additions.push(definition::<M>(dialect, i, c));
            continue;
        };
        let primary = i == M::PRIMARY_KEY;
        if !found.writable
            || !compatible(dialect, c.kind, found.sql_type)
            || c.nullable != found.nullable
            || primary != found.primary
            || (primary && M::GENERATED) != found.identity
        {
            return Err(Error::Migration(format!(
                "{table}.{name} incompatível com o modelo. Verifique o tipo ({}), nulabilidade, chave primária, identidade e geração da coluna",
                found.sql_type
            )));
        }
    }
    // Um único DDL evita aplicar parte de um conjunto de colunas no Oracle.
    let statements = if additions.is_empty() {
        vec![]
    } else {
        vec![match dialect {
            Dialect::Postgres => format!(
                "ALTER TABLE {table} ADD COLUMN {}",
                additions.join(", ADD COLUMN ")
            ),
            Dialect::Oracle => format!("ALTER TABLE {table} ADD ({})", additions.join(", ")),
        }]
    };
    Ok(Plan {
        table: M::TABLE,
        statements,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NaiveDateTime;

    #[derive(Model)]
    #[arara(table = "app.tarefas", crate_path = "crate")]
    struct Tarefa {
        #[arara(generated)]
        id: i64,
        #[arara(column = "rotulo")]
        nome: String,
        concluida: Option<bool>,
        #[arara(soft_delete)]
        excluida_em: Option<NaiveDateTime>,
    }

    fn column(name: &str, sql_type: &str, pk: bool) -> Vec<Value> {
        vec![
            name.into(),
            sql_type.into(),
            false.into(),
            pk.into(),
            pk.into(),
            true.into(),
            true.into(),
        ]
    }

    #[test]
    fn ddl_for_both_dialects() -> Result<()> {
        let pg = plan::<Tarefa>(Dialect::Postgres, Tarefa::TABLE, &[])?;
        let ora = plan::<Tarefa>(Dialect::Oracle, Tarefa::TABLE, &[])?;
        assert_eq!(
            pg.statements,
            [
                "CREATE TABLE app.tarefas (id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, rotulo TEXT NOT NULL, concluida BOOLEAN, excluida_em TIMESTAMP(6))"
            ]
        );
        assert_eq!(
            ora.statements,
            [
                "CREATE TABLE app.tarefas (id NUMBER(19) GENERATED ALWAYS AS IDENTITY PRIMARY KEY, rotulo VARCHAR2(1000 CHAR) NOT NULL, concluida NUMBER(1) CHECK (concluida IN (0, 1)), excluida_em TIMESTAMP(6))"
            ]
        );
        Ok(())
    }

    #[derive(Model)]
    #[arara(table = "aorm_docs", crate_path = "crate")]
    struct Documento {
        id: crate::Uuid,
        dados: Option<crate::Json>,
    }

    #[test]
    fn uuid_and_json_types_and_constraints_are_dialect_specific() -> Result<()> {
        let pg = plan::<Documento>(Dialect::Postgres, Documento::TABLE, &[])?;
        assert_eq!(
            pg.statements,
            ["CREATE TABLE aorm_docs (id UUID PRIMARY KEY, dados JSONB)"]
        );
        let oracle = plan::<Documento>(Dialect::Oracle, Documento::TABLE, &[])?;
        assert_eq!(
            oracle.statements,
            [
                "CREATE TABLE aorm_docs (id RAW(16) PRIMARY KEY CHECK (LENGTH(RAWTOHEX(id)) = 32), dados VARCHAR2(4000 BYTE) CHECK (dados IS JSON STRICT OR dados = 'null'))"
            ]
        );
        for (dialect, key, ty, doc, json) in [
            (Dialect::Postgres, "id", "uuid", "dados", "jsonb"),
            (Dialect::Oracle, "ID", "RAW(16)", "DADOS", "JSON_TEXT"),
        ] {
            let mut cols = [column(key, ty, true), column(doc, json, false)];
            cols[0][3] = false.into();
            cols[1][2] = true.into();
            assert!(plan::<Documento>(dialect, Documento::TABLE, &cols)?.is_empty());
            cols[1][1] = "VARCHAR2".into();
            assert!(plan::<Documento>(dialect, Documento::TABLE, &cols).is_err());
            cols[1][1] = json.into();
            cols[0][1] = "RAW".into();
            assert!(plan::<Documento>(dialect, Documento::TABLE, &cols).is_err());
        }
        Ok(())
    }

    #[test]
    fn all_additions_share_one_ddl() -> Result<()> {
        let pg = [
            column("id", "bigint", true),
            column("rotulo", "character varying", false),
            column("legado", "integer", false),
        ];
        let ora = [
            column("ID", "NUMBER(19)", true),
            column("ROTULO", "VARCHAR2", false),
        ];
        assert_eq!(
            plan::<Tarefa>(Dialect::Postgres, Tarefa::TABLE, &pg)?.statements,
            [
                "ALTER TABLE app.tarefas ADD COLUMN concluida BOOLEAN, ADD COLUMN excluida_em TIMESTAMP(6)"
            ]
        );
        assert_eq!(
            plan::<Tarefa>(Dialect::Oracle, Tarefa::TABLE, &ora)?.statements,
            [
                "ALTER TABLE app.tarefas ADD (concluida NUMBER(1) CHECK (concluida IN (0, 1)), excluida_em TIMESTAMP(6))"
            ]
        );
        Ok(())
    }

    #[test]
    fn oracle_catalog_recognizes_the_complete_model() -> Result<()> {
        let mut ora = [
            column("ID", "NUMBER(19)", true),
            column("ROTULO", "VARCHAR2", false),
            column("CONCLUIDA", "NUMBER(1)", false),
            column("EXCLUIDA_EM", "TIMESTAMP(6)", false),
        ];
        ora[2][2] = true.into();
        ora[3][2] = true.into();
        assert!(plan::<Tarefa>(Dialect::Oracle, Tarefa::TABLE, &ora)?.is_empty());
        ora[3][1] = "TIMESTAMP(6) WITH TIME ZONE".into();
        assert!(plan::<Tarefa>(Dialect::Oracle, Tarefa::TABLE, &ora).is_err());
        Ok(())
    }

    #[test]
    fn fail_closed_on_conflicts() {
        let pg = Dialect::Postgres;
        let orig = [
            column("id", "bigint", true),
            column("rotulo", "text", false),
        ];
        assert!(plan::<Tarefa>(pg, Tarefa::TABLE, &orig[..1]).is_err());
        for (i, j, invalid) in [
            (0, 1, "integer".into()),
            (0, 3, false.into()),
            (0, 4, false.into()),
            (1, 4, true.into()),
            (1, 0, "Rotulo".into()),
            (1, 2, true.into()),
            (1, 5, false.into()),
            (1, 6, false.into()),
        ] {
            let mut rows = orig.clone();
            rows[i][j] = invalid;
            assert!(matches!(
                plan::<Tarefa>(pg, Tarefa::TABLE, &rows),
                Err(Error::Migration(_))
            ));
        }
        assert!(matches!(
            plan::<Tarefa>(pg, Tarefa::TABLE, &[vec![]]),
            Err(Error::Decode)
        ));
    }

    #[tokio::test]
    async fn schema_catalog_and_ddl_use_the_same_physical_table() -> Result<()> {
        struct Catalog(Dialect);
        #[async_trait::async_trait]
        impl Executor for Catalog {
            fn dialect(&self) -> Dialect {
                self.0
            }
            fn schema_name(&self) -> Option<&str> {
                Some("filial")
            }
            async fn run(&self, query: Statement) -> Result<crate::Outcome> {
                let params = match self.0 {
                    Dialect::Postgres => vec![Value::from("filial.aorm_docs")],
                    Dialect::Oracle => vec![Value::from("AORM_DOCS"), Value::from("FILIAL")],
                };
                assert_eq!(query.params, params);
                Ok(crate::Outcome {
                    affected: 0,
                    rows: vec![],
                })
            }
        }
        for dialect in [Dialect::Postgres, Dialect::Oracle] {
            let scope = Catalog(dialect);
            let create = inspect::<Documento>(&scope).await?;
            assert_eq!(create.table, "aorm_docs");
            assert!(create.statements[0].starts_with("CREATE TABLE filial.aorm_docs ("));
            let (id, ty) = match dialect {
                Dialect::Postgres => ("id", "uuid"),
                Dialect::Oracle => ("ID", "RAW(16)"),
            };
            let mut key = column(id, ty, true);
            key[3] = false.into();
            let add = plan::<Documento>(dialect, "filial.aorm_docs", &[key])?;
            assert_eq!(add.table, "aorm_docs");
            assert!(add.statements[0].starts_with("ALTER TABLE filial.aorm_docs ADD "));
            assert!(matches!(
                inspect::<Tarefa>(&scope).await,
                Err(Error::Invalid(_))
            ));
        }
        Ok(())
    }

    #[test]
    fn catalog_uses_schema_and_bind_parameters() {
        let pg = catalog(Dialect::Postgres, Tarefa::TABLE);
        assert_eq!(pg.params, [Value::from(Tarefa::TABLE)]);
        assert!(!pg.sql.contains(Tarefa::TABLE));
        let ora = catalog(Dialect::Oracle, Tarefa::TABLE);
        assert_eq!(ora.params, [Value::from("TAREFAS"), Value::from("APP")]);
        assert!(ora.sql.ends_with(":2"));
        let ora = catalog(Dialect::Oracle, "tarefas");
        assert!(ora.sql.contains("CURRENT_SCHEMA"));
        assert_eq!(ora.params, [Value::from("TAREFAS")]);
    }
}
