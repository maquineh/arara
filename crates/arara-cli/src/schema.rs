use crate::Result;
use std::collections::HashSet;

// O ORM emite identificadores sem aspas. Reserve a união das palavras-chave
// de Rust e dos dois dialetos para produzir o mesmo código nos dois bancos.
const RUST: &str = "
    as async await break const continue crate dyn else enum extern false fn for gen if impl in let
    loop match mod move mut pub ref return self static struct super trait true type unsafe use where
    while abstract become box do final macro override priv try typeof unsized virtual yield union";
const SQL: &str = "
    access add all alter and any asc audit between by char check cluster column column_value comment
    compress connect create current date decimal default delete desc distinct drop exclusive exists
    file float from grant group having identified immediate increment index initial insert integer
    intersect into is level like lock long maxextents minus mlslabel mode modify nested_table_id
    noaudit nocompress not nowait null number of offline on online option or order pctfree prior
    public raw rename resource revoke row rowid rownum rows select session set share size smallint
    start successful synonym sysdate table then to trigger uid unique update user validate values
    varchar varchar2 view whenever with
    analyse analyze array asymmetric authorization binary both case cast collate collation
    concurrently constraint cross current_catalog current_date current_role current_time
    current_timestamp current_user deferrable end except fetch foreign freeze full ilike initially
    inner isnull join lateral leading left limit localtime localtimestamp natural notnull offset only
    outer overlaps placing primary references returning right session_user similar some symmetric
    tablesample trailing using variadic verbose when window";

// O limite conservador de 30 bytes também atende a versões antigas de Oracle.
pub fn identifier(s: &str) -> bool {
    s.len() <= 30
        && s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !s.ends_with('_')
        && !s.contains("__")
        && !RUST.split_ascii_whitespace().any(|w| w == s)
}

fn sql_identifier(s: &str) -> bool {
    identifier(s) && !SQL.split_ascii_whitespace().any(|w| w == s)
}

pub struct Resource {
    pub module: String,
    pub model: String,
    pub table: String,
}

impl Resource {
    pub fn new(module: &str, table: &str) -> Result<Self> {
        if !identifier(module)
            || !sql_identifier(table)
            || matches!(
                module,
                "arara"
                    | "std"
                    | "core"
                    | "serde"
                    | "tokio"
                    | "input"
                    | "resource"
                    | "validate"
                    | "errors"
                    | "serialize"
                    | "deserialize"
                    | "field"
                    | "kind"
                    | "string"
                    | "result"
                    | "validation_errors"
                    | "crud"
            )
            || matches!(
                table,
                "docs"
                    | "realm"
                    | "health"
                    | "gateway"
                    | "admin"
                    | "arara_audit"
                    | "portal"
                    | "metrics"
                    | "graphql"
                    | "arara_sagas_v2"
                    | "arara_sagas_due_v2"
                    | "arara_events"
                    | "arara_streams"
                    | "arara_views"
                    | "arara_outbox"
                    | "arara_inbox"
                    | "arara_outbox_due"
            )
        {
            return Err("nome de recurso ou tabela inválido, reservado ou em conflito".into());
        }
        let mut model = String::new();
        for part in module.split('_') {
            model.push(part.as_bytes()[0].to_ascii_uppercase() as char);
            model.push_str(&part[1..]);
        }
        Ok(Self {
            module: module.into(),
            model,
            table: table.into(),
        })
    }

    pub fn parse(module: &str, args: &[String]) -> Result<(Self, Vec<Field>)> {
        let mut table = None;
        let mut names = HashSet::new();
        let mut fields = Vec::new();
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            if arg == "--table" && table.is_none() {
                table = Some(iter.next().ok_or("indique a tabela após --table")?.clone());
            } else {
                let field = Field::parse(arg)?;
                if !names.insert(field.name.clone()) {
                    return Err(format!("campo repetido: {}", field.name).into());
                }
                fields.push(field);
            }
        }
        if fields.is_empty() || fields.len() > 999 {
            return Err("informe de 1 a 999 campos além do id".into());
        }
        let table = table.unwrap_or_else(|| format!("{module}s"));
        Ok((Self::new(module, &table)?, fields))
    }
}

pub enum Kind {
    Text { min: i64, max: i64, email: bool },
    Integer { min: i64, max: i64 },
    Boolean,
}

pub struct Field {
    pub name: String,
    pub kind: Kind,
}

impl Field {
    fn parse(spec: &str) -> Result<Self> {
        let mut parts = spec.split(':');
        let name = parts.next().unwrap_or_default();
        if !sql_identifier(name) || name == "id" {
            return Err(format!("nome de campo inválido ou reservado: {name}").into());
        }
        let ty = parts.next().ok_or("esperado campo:tipo")?;
        let (mut min, mut max) = (None, None);
        for rule in parts {
            let (key, value) = rule.split_once('=').ok_or("use min=N ou max=N")?;
            let n: i64 = value.parse().map_err(|_| "limite fora de i64")?;
            match key {
                "min" if min.is_none() => min = Some(n),
                "max" if max.is_none() => max = Some(n),
                _ => return Err(format!("regra inválida ou repetida: {rule}").into()),
            }
        }
        let kind = match ty {
            "bool" if min.is_none() && max.is_none() => Kind::Boolean,
            "i64" if min.unwrap_or(i64::MIN) <= max.unwrap_or(i64::MAX) => Kind::Integer {
                min: min.unwrap_or(i64::MIN),
                max: max.unwrap_or(i64::MAX),
            },
            "string" | "email" => {
                let (lower, upper, default_max) = if ty == "email" {
                    (5, 254, 254)
                } else {
                    (1, 1000, 255)
                };
                let (min, max) = (min.unwrap_or(lower), max.unwrap_or(default_max));
                if min < lower || max > upper || min > max {
                    return Err(format!("{ty} exige {lower} <= min <= max <= {upper}").into());
                }
                Kind::Text {
                    min,
                    max,
                    email: ty == "email",
                }
            }
            _ => return Err(format!("tipo ou limites inválidos: {spec}").into()),
        };
        Ok(Self {
            name: name.into(),
            kind,
        })
    }
}
