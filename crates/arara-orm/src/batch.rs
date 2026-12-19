//! As fatias limitam o tamanho do SQL. Só o fim da operação confirma a transação.
use super::{Query, Scope, checked};
use crate::database::Unit;
use crate::{Column, Decimal, Dialect, Error, Model, NaiveDateTime, Result, Statement, Value};
use std::collections::HashSet;

// Limites internos de parâmetros por INSERT. No Oracle restringimos também
// o total de colunas dos vários INTO, com margem para bancos antigos.
fn insert_size<M: Model>(dialect: Dialect, requested: usize) -> usize {
    let budget = match dialect {
        Dialect::Postgres => 60_000,
        Dialect::Oracle => 900,
    };
    requested.min((budget / M::COLUMNS.len()).max(1))
}

// Chaves já passaram por checked(). Os bits distinguem valores f64 finitos
// sem arredondamento. Zero positivo e zero negativo são a mesma chave.
#[derive(PartialEq, Eq, Hash)]
enum Id<'a> {
    I32(i32),
    I64(i64),
    Text(&'a str),
    Bool(bool),
    F64(u64),
    Decimal(Decimal),
    Timestamp(NaiveDateTime),
    Bytes(&'a [u8]),
    Uuid(crate::Uuid),
}

fn distinct_ids<V: Clone + Into<Value>>(pk: &Column, ids: &[V]) -> Result<Vec<Value>> {
    let values = ids
        .iter()
        .map(|id| checked(pk, &id.clone().into()))
        .collect::<Result<Vec<_>>>()?;
    let mut seen = HashSet::with_capacity(ids.len());
    let mut unique = Vec::with_capacity(ids.len());
    for value in &values {
        let key = match value {
            Value::I32(v) => Id::I32(*v),
            Value::I64(v) => Id::I64(*v),
            Value::Text(v) => Id::Text(v),
            Value::Bool(v) => Id::Bool(*v),
            Value::F64(v) => Id::F64(if *v == 0.0 { 0 } else { v.to_bits() }),
            Value::Decimal(v) => Id::Decimal(*v),
            Value::Timestamp(v) => Id::Timestamp(*v),
            Value::Bytes(v) => Id::Bytes(v),
            Value::Uuid(v) => Id::Uuid(*v),
            Value::Json(_) => return Err(Error::Invalid("chave JSON em lote")),
            Value::Null(_) => return Err(Error::Invalid("chave nula em lote")),
        };
        if seen.insert(key) {
            unique.push(value.clone());
        }
    }
    Ok(unique)
}

impl<M: Model> Query<'_, M> {
    fn check_batch(&self, size: usize) -> Result<&'static Column> {
        let key = self.writing(false)?;
        if size == 0 {
            return Err(Error::Invalid("o tamanho do lote deve ser positivo"));
        }
        if self.scope != Scope::Live || self.allow_all || !self.predicates.is_empty() {
            return Err(Error::Invalid(
                "lote exige uma consulta sem filtros ou opções",
            ));
        }
        Ok(key)
    }

    // O caminho de várias linhas só é usado com chave explícita e sem hooks.
    // O mesmo compilador de INSERT valida cada modelo antes de compor o SQL.
    fn insert_many(&self, rows: &[M], created: &mut Vec<M>) -> Result<Statement> {
        let columns = M::COLUMNS
            .iter()
            .map(|c| c.name)
            .collect::<Vec<_>>()
            .join(", ");
        let target = format!("INTO {} ({columns}) VALUES ", super::table::<M>(self.db)?);
        let mut params = Vec::with_capacity(rows.len() * M::COLUMNS.len());
        let mut groups = Vec::with_capacity(rows.len());
        let dialect = self.db.dialect();
        for row in rows {
            let binds = self.insert_sql(row)?.params;
            created.push(M::from_row(&binds)?);
            let slots = binds
                .into_iter()
                .map(|v| self.bind(&mut params, v))
                .collect::<Vec<_>>()
                .join(", ");
            groups.push(match dialect {
                Dialect::Postgres => format!("({slots})"),
                Dialect::Oracle => format!("{target}({slots})"),
            });
        }
        let sql = match dialect {
            Dialect::Postgres => format!("INSERT {target}{}", groups.join(", ")),
            Dialect::Oracle => format!("INSERT ALL {} SELECT 1 FROM DUAL", groups.join(" ")),
        };
        Ok(Statement::new(sql, params, vec![]))
    }

    /// Insere na ordem de entrada e devolve os modelos com as chaves atribuídas.
    /// Usa um INSERT por grupo quando as chaves são explícitas e não há hooks.
    pub async fn create_in_batches(self, items: &[M], size: usize) -> Result<Vec<M>> {
        self.check_batch(size)?;
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let unit = Unit::begin(self.db).await?;
        let db = unit.executor();
        let result = async {
            let mut created = Vec::with_capacity(items.len());
            for chunk in items.chunks(insert_size::<M>(db.dialect(), size)) {
                if M::GENERATED || M::HOOKS.is_some() || chunk.len() == 1 {
                    for item in chunk {
                        created.push(Query::<M>::new(db).create(item).await?);
                    }
                } else {
                    let statement = self.insert_many(chunk, &mut created)?;
                    if db.run(statement).await?.affected != chunk.len() as u64 {
                        return Err(Error::Decode);
                    }
                }
            }
            Ok(created)
        }
        .await;
        unit.finish(result).await
    }

    /// Atualiza cada modelo pela chave primária, com os hooks normais de save.
    pub async fn save_in_batches(self, items: &[M], size: usize) -> Result<u64> {
        self.check_batch(size)?;
        if items.is_empty() {
            return Ok(0);
        }
        let unit = Unit::begin(self.db).await?;
        let db = unit.executor();
        let result = async {
            let mut affected = 0;
            for chunk in items.chunks(size) {
                for item in chunk {
                    affected += Query::<M>::new(db).save(item).await?;
                }
            }
            Ok(affected)
        }
        .await;
        unit.finish(result).await
    }

    /// Aplica as mesmas alterações às chaves distintas em grupos de até mil.
    pub async fn update_in_batches<V: Clone + Into<Value>>(
        self,
        ids: &[V],
        changes: &[(&str, Value)],
        size: usize,
    ) -> Result<u64> {
        self.write_ids(ids, Some(changes), size).await
    }

    /// Exclui as chaves distintas, respeitando a exclusão lógica do modelo.
    pub async fn delete_in_batches<V: Clone + Into<Value>>(
        self,
        ids: &[V],
        size: usize,
    ) -> Result<u64> {
        self.write_ids(ids, None, size).await
    }

    async fn write_ids<V: Clone + Into<Value>>(
        self,
        ids: &[V],
        changes: Option<&[(&str, Value)]>,
        size: usize,
    ) -> Result<u64> {
        let key = self.check_batch(size)?;
        if ids.is_empty() {
            return Ok(0);
        }
        let unit = Unit::begin(self.db).await?;
        let db = unit.executor();
        let result = async {
            let mut affected = 0;
            let values = distinct_ids(key, ids)?;
            for chunk in values.chunks(size.min(1_000)) {
                let q = Query::<M>::new(db).filter_in(key.name, chunk.iter().cloned());
                affected += match changes {
                    Some(fields) => q.updates(fields).await?,
                    None => q.delete().await?,
                };
            }
            Ok(affected)
        }
        .await;
        unit.finish(result).await
    }
}
