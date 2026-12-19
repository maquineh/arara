//! Construtor de SQL com nomes permitidos pelo modelo e binds separados.
use crate::database::Unit;
use crate::{Column, Dialect, Error, Executor, Field, Kind, Model, Result, Statement, Value};
use crate::{Preload, preload::Load};
use std::collections::HashSet;

#[path = "batch.rs"]
mod batch;
#[path = "joins.rs"]
mod joins;
pub use joins::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    Live,
    All,
    Deleted,
}

#[derive(Clone, Copy)]
enum Removal {
    Delete,
    Force,
    Restore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
    Like,
}
impl Op {
    fn sql(self) -> &'static str {
        match self {
            Self::Eq => "=",
            Self::Ne => "<>",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Like => "LIKE",
        }
    }
}
enum Predicate {
    Compare(String, Op, Value),
    In(String, Vec<Value>),
}

/// Página numerada a partir de 1. Um conjunto vazio possui zero páginas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<M> {
    pub items: Vec<M>,
    pub page: u64,
    pub per_page: u64,
    pub total: u64,
    pub total_pages: u64,
}

impl<M> Page<M> {
    pub fn has_next(&self) -> bool {
        self.page < self.total_pages
    }
    pub fn has_previous(&self) -> bool {
        self.page > 1 && self.total > 0
    }
}

/// Os identificadores precisam constar no mapeamento do modelo. Filtros são
/// combinados com AND. Um builder é consumido ao executar cada operação.
#[must_use]
pub struct Query<'a, M: Model> {
    db: &'a dyn Executor,
    predicates: Vec<Predicate>,
    sort: Vec<(String, bool)>,
    limit: Option<u64>,
    offset: u64,
    lock: bool,
    allow_all: bool,
    scope: Scope,
    preloads: Vec<Load<M>>,
}
pub(crate) fn identifier(name: &str) -> bool {
    name.len() <= 63
        && name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(crate) fn table<M: Model>(db: &dyn Executor) -> Result<String> {
    validate::<M>()?;
    match db.schema_name() {
        None => Ok(M::TABLE.to_owned()),
        Some(schema) if identifier(schema) && !M::TABLE.contains('.') => {
            Ok(format!("{schema}.{}", M::TABLE))
        }
        Some(_) => Err(Error::Invalid("schema inválido ou modelo já qualificado")),
    }
}

pub(crate) fn validate<M: Model>() -> Result<&'static Column> {
    if M::TABLE.split('.').count() > 2 || !M::TABLE.split('.').all(identifier) {
        return Err(Error::Invalid("nome de tabela inválido"));
    }
    let pk = M::COLUMNS
        .get(M::PRIMARY_KEY)
        .ok_or(Error::Invalid("chave primária ausente"))?;
    if pk.kind == Kind::Json || pk.nullable || (M::GENERATED && pk.kind != Kind::I64) {
        return Err(Error::Invalid("chave primária inválida"));
    }
    if let Some(index) = M::SOFT_DELETE
        && !matches!(
            M::COLUMNS.get(index),
            Some(Column {
                kind: Kind::Timestamp,
                nullable: true,
                ..
            })
        )
    {
        return Err(Error::Invalid("soft_delete exige timestamp opcional"));
    }
    let mut names = HashSet::new();
    for c in M::COLUMNS {
        if !identifier(c.name) || !names.insert(c.name.to_ascii_lowercase()) {
            return Err(Error::Invalid("nome de coluna inválido ou repetido"));
        }
    }
    Ok(pk)
}
fn column<M: Model>(name: &str) -> Result<&'static Column> {
    M::COLUMNS
        .iter()
        .find(|c| c.name == name)
        .ok_or(Error::Invalid("coluna fora do modelo"))
}
// Literais Rust sem sufixo são i32 por padrão. Promova-os para i64 quando
// necessário e só aceite a conversão inversa se o valor couber na coluna.
fn checked(c: &Column, v: &Value) -> Result<Value> {
    let value = match (c.kind, v) {
        (Kind::I64, Value::I32(n)) => Value::I64((*n).into()),
        (Kind::I32, Value::I64(n)) => {
            Value::I32(i32::try_from(*n).map_err(|_| Error::Invalid("inteiro fora da faixa"))?)
        }
        (_, Value::Null(_)) if !c.nullable => {
            return Err(Error::Invalid("NULL em coluna obrigatória"));
        }
        (_, Value::F64(v)) if !v.is_finite() => return Err(Error::Invalid("f64 não finito")),
        (_, Value::Timestamp(t))
            if t.and_utc().timestamp_subsec_nanos() >= 1_000_000_000
                || t.and_utc().timestamp_subsec_nanos() % 1000 != 0 =>
        {
            return Err(Error::Invalid(
                "timestamp fora da precisão de microssegundos",
            ));
        }
        (_, _) if c.kind == v.kind() => v.clone(),
        _ => return Err(Error::Invalid("valor de tipo incompatível com a coluna")),
    };
    Ok(value)
}

impl<'a, M: Model> Query<'a, M> {
    pub fn new(db: &'a dyn Executor) -> Self {
        Self {
            db,
            predicates: vec![],
            sort: vec![],
            limit: None,
            offset: 0,
            lock: false,
            allow_all: false,
            scope: Scope::Live,
            preloads: vec![],
        }
    }
    /// Inclui um plano de carregamento, com subplanos opcionais em cada relação.
    pub fn preload(mut self, plan: Preload<M>) -> Self {
        self.preloads.extend(plan.steps);
        self
    }
    /// Carrega o conjunto de filhos para cada linha, após paginar os pais.
    pub fn preload_has_many<C: Model + Clone>(
        self,
        foreign_key: &'static str,
        put: fn(&mut M, Vec<C>),
    ) -> Self {
        self.preload(Preload::new().has_many(foreign_key, put))
    }
    /// Carrega no máximo um filho por linha, verificando a cardinalidade.
    pub fn preload_has_one<C: Model + Clone>(
        self,
        foreign_key: &'static str,
        put: fn(&mut M, Option<C>),
    ) -> Self {
        self.preload(Preload::new().has_one(foreign_key, put))
    }
    /// Busca pais em lote a partir da chave estrangeira deste modelo.
    pub fn preload_belongs_to<P: Model + Clone>(
        self,
        foreign_key: &'static str,
        put: fn(&mut M, Option<P>),
    ) -> Self {
        self.preload(Preload::new().belongs_to(foreign_key, put))
    }
    /// Carrega as duas chaves da tabela de vínculo e seus destinos.
    pub fn preload_many_to_many<J: Model, T: Model + Clone>(
        self,
        source: &'static str,
        target: &'static str,
        put: fn(&mut M, Vec<T>),
    ) -> Self {
        self.preload(Preload::new().many_to_many::<J, T>(source, target, put))
    }
    pub fn filter(self, field: &str, v: impl Into<Value>) -> Self {
        self.filter_op(field, Op::Eq, v)
    }
    pub fn filter_op(mut self, field: &str, op: Op, v: impl Into<Value>) -> Self {
        self.predicates
            .push(Predicate::Compare(field.into(), op, v.into()));
        self
    }
    pub fn filter_in<V: Into<Value>>(
        mut self,
        field: &str,
        items: impl IntoIterator<Item = V>,
    ) -> Self {
        self.predicates.push(Predicate::In(
            field.into(),
            items.into_iter().map(Into::into).collect(),
        ));
        self
    }
    pub fn order_by(mut self, field: &str) -> Self {
        self.sort.push((field.into(), false));
        self
    }
    pub fn order_desc(mut self, field: &str) -> Self {
        self.sort.push((field.into(), true));
        self
    }
    pub fn limit(mut self, n: u64) -> Self {
        self.limit = Some(n);
        self
    }
    pub fn offset(mut self, n: u64) -> Self {
        self.offset = n;
        self
    }
    pub fn for_update(mut self) -> Self {
        self.lock = true;
        self
    }
    /// Permite alteração ou remoção de todos os registros sem filtro.
    pub fn allow_all(mut self) -> Self {
        self.allow_all = true;
        self
    }

    /// Inclui registros excluídos apenas na consulta atual.
    pub fn with_deleted(mut self) -> Self {
        self.scope = Scope::All;
        self
    }
    /// Seleciona apenas registros que possuem data de exclusão.
    pub fn only_deleted(mut self) -> Self {
        self.scope = Scope::Deleted;
        self
    }
    fn bind(&self, params: &mut Vec<Value>, v: Value) -> String {
        params.push(v);
        self.db.dialect().placeholder(params.len())
    }
    fn conditions(&self, params: &mut Vec<Value>) -> Result<String> {
        self.conditions_for(params, self.scope)
    }
    fn conditions_for(&self, params: &mut Vec<Value>, scope: Scope) -> Result<String> {
        let mut predicates = vec![];
        match (M::SOFT_DELETE, scope) {
            (Some(i), Scope::Live) => predicates.push(format!("{} IS NULL", M::COLUMNS[i].name)),
            (Some(i), Scope::Deleted) => {
                predicates.push(format!("{} IS NOT NULL", M::COLUMNS[i].name))
            }
            (None, Scope::Deleted) => return Err(Error::Invalid("modelo sem soft_delete")),
            _ => {}
        }
        for pred in &self.predicates {
            match pred {
                Predicate::Compare(field, op, v) => {
                    let c = column::<M>(field)?;
                    let val = checked(c, v)?;
                    if matches!(val, Value::Null(_)) {
                        let qualifier = match op {
                            Op::Eq => "IS NULL",
                            Op::Ne => "IS NOT NULL",
                            _ => return Err(Error::Invalid("operador inválido com NULL")),
                        };
                        predicates.push(format!("{field} {qualifier}"));
                    } else {
                        if *op == Op::Like && c.kind != Kind::Text {
                            return Err(Error::Invalid("LIKE requer texto"));
                        }
                        let var = self.bind(params, val);
                        predicates.push(format!("{} {} {}", c.name, op.sql(), var));
                    }
                }
                Predicate::In(field, items) => {
                    let c = column::<M>(field)?;
                    if items.len() > 1000 {
                        return Err(Error::Invalid("IN suporta até 1000 valores por filtro"));
                    }
                    if items.is_empty() {
                        predicates.push("1=0".into());
                        continue;
                    }
                    let mut vars = vec![];
                    for v in items {
                        if matches!(v, Value::Null(_)) {
                            return Err(Error::Invalid("NULL em IN"));
                        }
                        vars.push(self.bind(params, checked(c, v)?));
                    }
                    predicates.push(format!("{} IN ({})", c.name, vars.join(", ")));
                }
            }
        }
        Ok(if predicates.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", predicates.join(" AND "))
        })
    }

    fn projection(&self, names: &[&str]) -> Result<Statement> {
        let pk = validate::<M>()?;
        let cols = if names.is_empty() {
            M::COLUMNS.iter().collect::<Vec<_>>()
        } else {
            names
                .iter()
                .map(|n| column::<M>(n))
                .collect::<Result<Vec<_>>>()?
        };
        let selection = cols.iter().map(|c| c.name).collect::<Vec<_>>().join(", ");
        let mut params = vec![];
        let mut sql = format!(
            "SELECT {selection} FROM {}{}",
            table::<M>(self.db)?,
            self.conditions(&mut params)?
        );
        let mut order = vec![];
        let mut has_pk = false;
        for (name, desc) in &self.sort {
            let c = column::<M>(name)?;
            has_pk |= c.name == pk.name;
            order.push(format!("{} {}", c.name, if *desc { "DESC" } else { "ASC" }));
        }
        let page = self.limit.is_some() || self.offset > 0;
        if page && !has_pk {
            order.push(format!("{} ASC", pk.name));
        }
        if !order.is_empty() {
            sql.push_str(&format!(" ORDER BY {}", order.join(", ")));
        }
        let n = |v| {
            i64::try_from(v)
                .map(Value::I64)
                .map_err(|_| Error::Invalid("limite ou deslocamento fora da faixa"))
        };
        match self.db.dialect() {
            Dialect::Postgres => {
                if let Some(l) = self.limit {
                    sql.push_str(&format!(" LIMIT {}", self.bind(&mut params, n(l)?)));
                }
                if self.offset > 0 {
                    sql.push_str(&format!(
                        " OFFSET {}",
                        self.bind(&mut params, n(self.offset)?)
                    ));
                }
            }
            Dialect::Oracle => {
                if self.lock && page {
                    return Err(Error::Invalid("Oracle não combina paginação e FOR UPDATE"));
                }
                if self.offset > 0 {
                    sql.push_str(&format!(
                        " OFFSET {} ROWS",
                        self.bind(&mut params, n(self.offset)?)
                    ));
                }
                if let Some(l) = self.limit {
                    sql.push_str(&format!(
                        " FETCH NEXT {} ROWS ONLY",
                        self.bind(&mut params, n(l)?)
                    ));
                }
            }
        }
        if self.lock {
            if !self.db.in_transaction() {
                return Err(Error::Invalid("FOR UPDATE exige transação"));
            }
            sql.push_str(" FOR UPDATE");
        }
        Ok(Statement::new(
            sql,
            params,
            cols.iter().map(|c| c.kind).collect(),
        ))
    }
    /// Inspeciona o SQL e os binds sem executar a consulta.
    pub fn select_sql(&self) -> Result<Statement> {
        self.projection(&[])
    }
    pub async fn find(self) -> Result<Vec<M>> {
        let rows = self.db.run(self.select_sql()?).await?.rows;
        let mut models = rows
            .iter()
            .map(|r| M::from_row(r))
            .collect::<Result<Vec<_>>>()?;
        if let Some(hooks) = M::HOOKS {
            for item in &mut models {
                if let Err(error) = (hooks.after_find)(item) {
                    self.db.mark_failed();
                    return Err(error);
                }
            }
        }
        for load in self.preloads {
            load(self.db, &mut models).await?;
        }
        Ok(models)
    }
    pub async fn first(mut self) -> Result<Option<M>> {
        self.limit = Some(self.limit.unwrap_or(1).min(1));
        Ok(self.find().await?.into_iter().next())
    }
    pub async fn get(self, id: impl Into<Value>) -> Result<Option<M>> {
        let key = validate::<M>()?;
        let mut rows = self.filter(key.name, id).find().await?;
        if rows.len() > 1 {
            return Err(Error::Decode);
        }
        Ok(rows.pop())
    }
    pub async fn project(self, fields: &[&str]) -> Result<Vec<Vec<Value>>> {
        if !self.preloads.is_empty() {
            return Err(Error::Invalid("preload exige retorno de modelos"));
        }
        if fields.is_empty() {
            return Err(Error::Invalid("projeção vazia"));
        }
        Ok(self.db.run(self.projection(fields)?).await?.rows)
    }
    pub async fn pluck<T: Field>(self, field: &str) -> Result<Vec<T>> {
        let c = column::<M>(field)?;
        if c.kind != T::KIND {
            return Err(Error::Decode);
        }
        self.project(&[field])
            .await?
            .iter()
            .map(|row| T::from_value(row.first().ok_or(Error::Decode)?))
            .collect()
    }
    /// Conta os registros filtrados antes da paginação.
    pub async fn count(self) -> Result<i64> {
        self.total_matching().await
    }
    /// Conta e busca uma página. A ordenação inclui a chave primária para
    /// desempate. O isolamento das duas leituras depende do executor.
    pub async fn paginate(mut self, page: u64, per_page: u64) -> Result<Page<M>> {
        self.set_page(page, per_page)?;
        let total = u64::try_from(self.total_matching().await?).map_err(|_| Error::Decode)?;
        let items = if self.offset >= total {
            Vec::new()
        } else {
            self.find().await?
        };
        Ok(Page {
            items,
            page,
            per_page,
            total,
            total_pages: total.div_ceil(per_page),
        })
    }

    fn set_page(&mut self, page: u64, per_page: u64) -> Result<()> {
        if page == 0 || !(1..=1000).contains(&per_page) {
            return Err(Error::Invalid(
                "página inicia em 1 e tamanho deve estar entre 1 e 1000",
            ));
        }
        if self.limit.is_some() || self.offset != 0 || self.lock {
            return Err(Error::Invalid(
                "paginate não aceita limit, offset ou for_update",
            ));
        }
        self.offset = (page - 1)
            .checked_mul(per_page)
            .filter(|&n| n <= i64::MAX as u64)
            .ok_or(Error::Invalid("página fora da faixa"))?;
        self.limit = Some(per_page);
        Ok(())
    }

    async fn total_matching(&self) -> Result<i64> {
        validate::<M>()?;
        if self.lock {
            return Err(Error::Invalid("COUNT não bloqueia linhas"));
        }
        for (field, _) in &self.sort {
            column::<M>(field)?;
        }
        let mut params = vec![];
        let sql = format!(
            "SELECT COUNT(*) FROM {}{}",
            table::<M>(self.db)?,
            self.conditions(&mut params)?
        );
        let out = self
            .db
            .run(Statement::new(sql, params, vec![Kind::I64]))
            .await?;
        match out.rows.as_slice() {
            [row] => match row.as_slice() {
                [Value::I64(n)] => Ok(*n),
                _ => Err(Error::Decode),
            },
            _ => Err(Error::Decode),
        }
    }

    fn writing(&self, needs_filter: bool) -> Result<&'static Column> {
        let key = validate::<M>()?;
        if !self.preloads.is_empty() {
            return Err(Error::Invalid("preload não se aplica a escrita"));
        }
        if self.limit.is_some() || self.offset != 0 || !self.sort.is_empty() || self.lock {
            return Err(Error::Invalid(
                "escrita com ordenação, bloqueio ou paginação",
            ));
        }
        if needs_filter && !self.allow_all && self.predicates.is_empty() {
            return Err(Error::MissingFilter);
        }
        Ok(key)
    }
    fn insert(&self, values: &[Value]) -> Result<Statement> {
        let pk = self.writing(false)?;
        if !self.predicates.is_empty() || self.allow_all || self.scope != Scope::Live {
            return Err(Error::Invalid(
                "INSERT não aceita filtro, escopo ou allow_all",
            ));
        }
        if values.len() != M::COLUMNS.len() {
            return Err(Error::Decode);
        }
        let mut cols = vec![];
        let mut params = vec![];
        let mut slots = vec![];
        for (i, (col, v)) in M::COLUMNS.iter().zip(values).enumerate() {
            if M::GENERATED && i == M::PRIMARY_KEY {
                continue;
            }
            if M::SOFT_DELETE == Some(i) && !matches!(v, Value::Null(_)) {
                return Err(Error::Invalid("INSERT exige data de exclusão nula"));
            }
            cols.push(col.name);
            slots.push(self.bind(&mut params, checked(col, v)?));
        }
        let mut sql = if cols.is_empty() {
            match self.db.dialect() {
                Dialect::Postgres => format!("INSERT INTO {} DEFAULT VALUES", table::<M>(self.db)?),
                Dialect::Oracle => {
                    format!(
                        "INSERT INTO {} ({}) VALUES (DEFAULT)",
                        table::<M>(self.db)?,
                        pk.name
                    )
                }
            }
        } else {
            format!(
                "INSERT INTO {} ({}) VALUES ({})",
                table::<M>(self.db)?,
                cols.join(", "),
                slots.join(", ")
            )
        };
        let mut columns = vec![];
        if M::GENERATED {
            columns.push(Kind::I64);
            sql.push_str(&format!(" RETURNING {}", pk.name));
            if self.db.dialect() == Dialect::Oracle {
                sql.push_str(&format!(" INTO :{}", params.len() + 1));
            }
        }
        Ok(Statement {
            sql,
            params,
            columns,
            returning: M::GENERATED,
        })
    }
    pub fn insert_sql(&self, model: &M) -> Result<Statement> {
        self.insert(&model.values())
    }
    /// Devolve os valores enviados com a chave gerada. Para defaults ou
    /// triggers que alteram outras colunas, leia novamente com get().
    pub async fn create(self, model: &M) -> Result<M> {
        let unit = Unit::write::<M>(self.db).await?;
        let result = async {
            let mut values = model.values();
            if let Some(hooks) = M::HOOKS {
                let mut item = M::from_row(&values)?;
                (hooks.before_save)(&mut item)?;
                (hooks.before_create)(&mut item)?;
                values = item.values();
            }
            let result = unit.executor().run(self.insert(&values)?).await?;
            if result.affected != 1 {
                return Err(Error::Decode);
            }
            if M::GENERATED {
                match result.rows.as_slice() {
                    [row] => match row.as_slice() {
                        [Value::I64(key)] => values[M::PRIMARY_KEY] = Value::I64(*key),
                        _ => return Err(Error::Decode),
                    },
                    _ => return Err(Error::Decode),
                }
            }
            let item = M::from_row(&values)?;
            if let Some(hooks) = M::HOOKS {
                (hooks.after_create)(&item)?;
                (hooks.after_save)(&item)?;
            }
            Ok(item)
        }
        .await;
        unit.finish(result).await
    }
    pub fn update_sql(&self, changes: &[(&str, Value)]) -> Result<Statement> {
        let pk = self.writing(true)?;
        if changes.is_empty() {
            return Err(Error::Invalid("UPDATE vazio"));
        }
        let mut params = vec![];
        let mut fields = vec![];
        let mut names = HashSet::new();
        for (name, v) in changes {
            let c = column::<M>(name)?;
            if M::SOFT_DELETE.is_some_and(|i| c.name == M::COLUMNS[i].name) {
                return Err(Error::Invalid(
                    "use delete ou restore para a coluna soft_delete",
                ));
            }
            if c.name == pk.name || !names.insert(c.name) {
                return Err(Error::Invalid(
                    "chave primária ou coluna repetida no UPDATE",
                ));
            }
            fields.push(format!(
                "{} = {}",
                c.name,
                self.bind(&mut params, checked(c, v)?)
            ));
        }
        let sql = format!(
            "UPDATE {} SET {}{}",
            table::<M>(self.db)?,
            fields.join(", "),
            self.conditions(&mut params)?
        );
        Ok(Statement::new(sql, params, vec![]))
    }
    pub async fn update(self, field: &str, value: impl Into<Value>) -> Result<u64> {
        self.updates(&[(field, value.into())]).await
    }
    pub async fn updates(self, changes: &[(&str, Value)]) -> Result<u64> {
        let unit = Unit::write::<M>(self.db).await?;
        let result = self.apply_update(unit.executor(), changes).await;
        unit.finish(result).await
    }

    async fn apply_update(
        &self,
        executor: &dyn Executor,
        changes: &[(&str, Value)],
    ) -> Result<u64> {
        let stmt = self.update_sql(changes)?;
        if let Some(hooks) = M::HOOKS {
            (hooks.before_update)(changes)?;
        }
        let count = executor.run(stmt).await?.affected;
        if let Some(hooks) = M::HOOKS {
            (hooks.after_update)(count)?;
        }
        Ok(count)
    }

    /// Atualiza os campos editáveis da linha identificada pela chave.
    /// A coluna de exclusão lógica é controlada só por delete e restore.
    pub async fn save(self, item: &M) -> Result<u64> {
        let unit = Unit::write::<M>(self.db).await?;
        let result = async {
            let key = validate::<M>()?;
            let mut values = item.values();
            if values.len() != M::COLUMNS.len() {
                return Err(Error::Decode);
            }
            let id = values[M::PRIMARY_KEY].clone();
            let prepared = if let Some(hooks) = M::HOOKS {
                let mut model = M::from_row(&values)?;
                (hooks.before_save)(&mut model)?;
                let next = model.values();
                if next.len() != values.len()
                    || next[M::PRIMARY_KEY] != id
                    || M::SOFT_DELETE.is_some_and(|i| next[i] != values[i])
                {
                    return Err(Error::Invalid(
                        "hook alterou chave ou data de exclusão no save",
                    ));
                }
                values = next;
                Some(model)
            } else {
                None
            };
            let changes = M::COLUMNS
                .iter()
                .zip(&values)
                .enumerate()
                .filter(|(i, _)| *i != M::PRIMARY_KEY && Some(*i) != M::SOFT_DELETE)
                .map(|(_, (c, v))| (c.name, v.clone()))
                .collect::<Vec<_>>();
            let count = self
                .filter(key.name, id)
                .apply_update(unit.executor(), &changes)
                .await?;
            if count > 0
                && let (Some(hooks), Some(model)) = (M::HOOKS, prepared)
            {
                (hooks.after_save)(&model)?;
            }
            Ok(count)
        }
        .await;
        unit.finish(result).await
    }

    fn removal_sql(&self, operation: Removal) -> Result<Statement> {
        self.writing(true)?;
        let mut params = vec![];
        let (command, scope) = match (operation, M::SOFT_DELETE) {
            (Removal::Restore, None) => return Err(Error::Invalid("modelo sem soft_delete")),
            (Removal::Restore, Some(i)) => (
                format!(
                    "UPDATE {} SET {} = NULL",
                    table::<M>(self.db)?,
                    M::COLUMNS[i].name
                ),
                Scope::Deleted,
            ),
            (Removal::Delete, Some(i)) => {
                if self.scope == Scope::Deleted {
                    return Err(Error::Invalid(
                        "registros já excluídos, use restore ou force_delete",
                    ));
                }
                let now = match self.db.dialect() {
                    Dialect::Postgres => "statement_timestamp() AT TIME ZONE 'UTC'",
                    Dialect::Oracle => "SYS_EXTRACT_UTC(SYSTIMESTAMP)",
                };
                (
                    format!(
                        "UPDATE {} SET {} = {now}",
                        table::<M>(self.db)?,
                        M::COLUMNS[i].name
                    ),
                    Scope::Live,
                )
            }
            _ => (format!("DELETE FROM {}", table::<M>(self.db)?), self.scope),
        };
        let clause = self.conditions_for(&mut params, scope)?;
        Ok(Statement::new(format!("{command}{clause}"), params, vec![]))
    }

    pub fn delete_sql(&self) -> Result<Statement> {
        self.removal_sql(Removal::Delete)
    }
    pub fn force_delete_sql(&self) -> Result<Statement> {
        self.removal_sql(Removal::Force)
    }
    pub fn restore_sql(&self) -> Result<Statement> {
        self.removal_sql(Removal::Restore)
    }

    async fn remove(self, operation: Removal) -> Result<u64> {
        let unit = Unit::write::<M>(self.db).await?;
        let result = async {
            let stmt = self.removal_sql(operation)?;
            let permanent = matches!(operation, Removal::Force) || M::SOFT_DELETE.is_none();
            if let Some(hooks) = M::HOOKS {
                match operation {
                    Removal::Restore => (hooks.before_restore)()?,
                    _ => (hooks.before_delete)(permanent)?,
                }
            }
            let n = unit.executor().run(stmt).await?.affected;
            if let Some(hooks) = M::HOOKS {
                match operation {
                    Removal::Restore => (hooks.after_restore)(n)?,
                    _ => (hooks.after_delete)(permanent, n)?,
                }
            }
            Ok(n)
        }
        .await;
        unit.finish(result).await
    }

    /// Marca o timestamp em modelos com soft_delete. Nos demais remove fisicamente.
    pub async fn delete(self) -> Result<u64> {
        self.remove(Removal::Delete).await
    }
    /// Apaga fisicamente as linhas selecionadas pelo escopo atual e pelos filtros.
    pub async fn force_delete(self) -> Result<u64> {
        self.remove(Removal::Force).await
    }
    /// Limpa a data apenas em registros excluídos, respeitando os filtros.
    pub async fn restore(self) -> Result<u64> {
        self.remove(Removal::Restore).await
    }
}
