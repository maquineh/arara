//! Consultas de leitura sobre várias fontes. Os aliases são posicionais.
//! Todo identificador usado no SQL é reconstruído a partir dos metadados.
use super::{Op, Predicate, Query, Scope, checked, column, table, validate};
use crate::{Column, Dialect, Error, Executor, Kind, Model, Result, Statement, Value};

struct Source {
    name: String,
    key: &'static str,
    columns: &'static [Column],
    deleted: Option<&'static str>,
    optional: bool,
}

impl Source {
    fn of<T: Model>(db: &dyn Executor, optional: bool) -> Result<Self> {
        let key = validate::<T>()?.name;
        Ok(Self {
            name: table::<T>(db)?,
            key,
            columns: T::COLUMNS,
            deleted: T::SOFT_DELETE.map(|i| T::COLUMNS[i].name),
            optional,
        })
    }

    fn column(&self, field: &str) -> Result<Column> {
        let mut col = self
            .columns
            .iter()
            .find(|c| c.name == field)
            .copied()
            .ok_or(Error::Invalid("coluna fora do modelo da junção"))?;
        // A linha ausente de um LEFT JOIN produz NULL até mesmo em uma PK.
        col.nullable |= self.optional;
        Ok(col)
    }
}

fn resolve(sources: &[Source], field: &str) -> Result<(String, Column)> {
    let (alias, name) = field.split_once('.').unwrap_or(("t0", field));
    let index = alias
        .strip_prefix('t')
        .and_then(|i| i.parse::<usize>().ok())
        .filter(|&i| i < sources.len() && alias == format!("t{i}"))
        .ok_or(Error::Invalid("alias ausente ou inválido na junção"))?;
    let col = sources[index].column(name)?;
    Ok((format!("t{index}.{}", col.name), col))
}

fn compatible(left: Kind, right: Kind) -> Result<()> {
    if left == right
        || matches!(
            (left, right),
            (Kind::I32, Kind::I64) | (Kind::I64, Kind::I32)
        )
    {
        Ok(())
    } else {
        Err(Error::Invalid(
            "tipos incompatíveis na junção ou subconsulta",
        ))
    }
}

struct Join {
    source: fn(&dyn Executor, bool) -> Result<Source>,
    optional: bool,
    from: String,
    to: String,
}

type Subquery<'a> =
    Box<dyn Fn(&dyn Executor, &[Source], &mut Vec<Value>) -> Result<String> + Send + Sync + 'a>;

/// SELECT com junções e subconsultas IN. A origem usa `t0`, seguida por
/// `t1`, `t2` etc. Nomes sem prefixo são sempre relativos ao modelo raiz.
/// Use [`Self::find`] para modelos ou [`Self::project`] para combinar colunas.
#[must_use]
pub struct JoinQuery<'a, M: Model> {
    root: Query<'a, M>,
    joins: Vec<Join>,
    subqueries: Vec<Subquery<'a>>,
}

impl<'a, M: Model> Query<'a, M> {
    fn relational(self) -> JoinQuery<'a, M> {
        JoinQuery {
            root: self,
            joins: vec![],
            subqueries: vec![],
        }
    }
    /// Junta linhas por igualdade entre colunas dos dois modelos.
    pub fn inner_join<J: Model>(self, from: &str, to: &str) -> JoinQuery<'a, M> {
        self.relational().inner_join::<J>(from, to)
    }
    /// Preserva linhas da origem sem correspondência ativa à direita.
    pub fn left_join<J: Model>(self, from: &str, to: &str) -> JoinQuery<'a, M> {
        self.relational().left_join::<J>(from, to)
    }
    /// Filtra por valores produzidos por outra consulta no mesmo executor.
    pub fn filter_in_subquery<S: Model>(
        self,
        field: &str,
        selected: &str,
        sub: Query<'a, S>,
    ) -> JoinQuery<'a, M> {
        self.relational().filter_in_subquery(field, selected, sub)
    }
}

impl<'a, M: Model> JoinQuery<'a, M> {
    fn add<J: Model>(mut self, from: &str, to: &str, optional: bool) -> Self {
        self.joins.push(Join {
            source: Source::of::<J>,
            optional,
            from: from.into(),
            to: to.into(),
        });
        self
    }
    /// `from` pode referenciar a raiz ou um alias já introduzido.
    pub fn inner_join<J: Model>(self, from: &str, to: &str) -> Self {
        self.add::<J>(from, to, false)
    }
    pub fn left_join<J: Model>(self, from: &str, to: &str) -> Self {
        self.add::<J>(from, to, true)
    }

    /// A consulta interna aceita filtros e o escopo de exclusão lógica.
    /// Ela usa a mesma lista de parâmetros e o mesmo executor da consulta externa.
    pub fn filter_in_subquery<S: Model>(
        mut self,
        field: &str,
        selected: &str,
        sub: Query<'a, S>,
    ) -> Self {
        let field = field.to_owned();
        let selected = selected.to_owned();
        self.subqueries.push(Box::new(move |db, sources, params| {
            if !std::ptr::addr_eq(db, sub.db)
                || db.dialect() != sub.db.dialect()
                || db.schema_name() != sub.db.schema_name()
            {
                return Err(Error::Invalid(
                    "subconsulta exige o mesmo executor da origem",
                ));
            }
            if sub.lock
                || sub.allow_all
                || !sub.preloads.is_empty()
                || !sub.sort.is_empty()
                || sub.limit.is_some()
                || sub.offset != 0
            {
                return Err(Error::Invalid(
                    "subconsulta IN aceita apenas filtros e escopo",
                ));
            }
            validate::<S>()?;
            let (name, outer) = resolve(sources, &field)?;
            let inner = column::<S>(&selected)?;
            compatible(outer.kind, inner.kind)?;
            let table = table::<S>(db)?;
            let clause = sub.conditions(params)?;
            Ok(format!(
                "{name} IN (SELECT {} FROM {table}{clause})",
                inner.name
            ))
        }));
        self
    }

    pub fn filter(self, field: &str, v: impl Into<Value>) -> Self {
        self.filter_op(field, Op::Eq, v)
    }
    pub fn filter_op(mut self, field: &str, op: Op, v: impl Into<Value>) -> Self {
        self.root = self.root.filter_op(field, op, v);
        self
    }
    pub fn filter_in<V: Into<Value>>(
        mut self,
        field: &str,
        items: impl IntoIterator<Item = V>,
    ) -> Self {
        self.root = self.root.filter_in(field, items);
        self
    }
    pub fn with_deleted(mut self) -> Self {
        self.root = self.root.with_deleted();
        self
    }
    pub fn only_deleted(mut self) -> Self {
        self.root = self.root.only_deleted();
        self
    }
    pub fn order_by(mut self, field: &str) -> Self {
        self.root = self.root.order_by(field);
        self
    }
    pub fn order_desc(mut self, field: &str) -> Self {
        self.root = self.root.order_desc(field);
        self
    }
    pub fn limit(mut self, n: u64) -> Self {
        self.root = self.root.limit(n);
        self
    }
    pub fn offset(mut self, n: u64) -> Self {
        self.root = self.root.offset(n);
        self
    }

    fn render_from(&self) -> Result<(String, Vec<Source>)> {
        let first = Source::of::<M>(self.root.db, false)?;
        let mut sql = format!(" FROM {} t0", first.name);
        let mut sources = vec![first];
        for j in &self.joins {
            let (from, outer) = resolve(&sources, &j.from)?;
            let join = (j.source)(self.root.db, j.optional)?;
            let key = join.column(&j.to)?;
            compatible(outer.kind, key.kind)?;
            let alias = sources.len();
            let method = if j.optional { "LEFT" } else { "INNER" };
            sql.push_str(&format!(
                " {method} JOIN {} t{alias} ON {from} = t{alias}.{}",
                join.name, key.name
            ));
            if let Some(deleted) = join.deleted {
                sql.push_str(&format!(" AND t{alias}.{deleted} IS NULL"));
            }
            sources.push(join);
        }
        Ok((sql, sources))
    }

    fn filters(&self, sources: &[Source], params: &mut Vec<Value>) -> Result<String> {
        let mut where_ = vec![];
        match (sources[0].deleted, self.root.scope) {
            (Some(name), Scope::Live) => where_.push(format!("t0.{name} IS NULL")),
            (Some(name), Scope::Deleted) => where_.push(format!("t0.{name} IS NOT NULL")),
            (None, Scope::Deleted) => return Err(Error::Invalid("modelo sem soft_delete")),
            _ => {}
        }
        for pred in &self.root.predicates {
            match pred {
                Predicate::Compare(field, op, v) => {
                    let (name, col) = resolve(sources, field)?;
                    let value = checked(&col, v)?;
                    if matches!(value, Value::Null(_)) {
                        let test = match op {
                            Op::Eq => "IS NULL",
                            Op::Ne => "IS NOT NULL",
                            _ => return Err(Error::Invalid("operador inválido com NULL")),
                        };
                        where_.push(format!("{name} {test}"));
                    } else {
                        if *op == Op::Like && col.kind != Kind::Text {
                            return Err(Error::Invalid("LIKE requer texto"));
                        }
                        let marker = self.root.bind(params, value);
                        where_.push(format!("{name} {} {marker}", op.sql()));
                    }
                }
                Predicate::In(field, items) => {
                    let (name, col) = resolve(sources, field)?;
                    if items.len() > 1000 {
                        return Err(Error::Invalid("IN suporta até 1000 valores por filtro"));
                    }
                    if items.is_empty() {
                        where_.push("1=0".to_owned());
                        continue;
                    }
                    let mut binds = Vec::with_capacity(items.len());
                    for item in items {
                        if matches!(item, Value::Null(_)) {
                            return Err(Error::Invalid("NULL em IN"));
                        }
                        binds.push(self.root.bind(params, checked(&col, item)?));
                    }
                    where_.push(format!("{name} IN ({})", binds.join(", ")));
                }
            }
        }
        for sub in &self.subqueries {
            where_.push(sub(self.root.db, sources, params)?);
        }
        Ok(if where_.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", where_.join(" AND "))
        })
    }

    fn suffix(&self, sources: &[Source], params: &mut Vec<Value>, count: bool) -> Result<String> {
        let mut order = Vec::new();
        let mut fields = Vec::new();
        for (name, desc) in &self.root.sort {
            let (name, _) = resolve(sources, name)?;
            let asc = if *desc { "DESC" } else { "ASC" };
            order.push(format!("{name} {asc}"));
            fields.push(name);
        }
        if count {
            return Ok(String::new());
        }
        let q = &self.root;
        if q.limit.is_some() || q.offset != 0 {
            for (i, src) in sources.iter().enumerate() {
                let key = format!("t{i}.{}", src.key);
                if !fields.contains(&key) {
                    order.push(format!("{key} ASC"));
                }
            }
        }
        let mut sql = if order.is_empty() {
            String::new()
        } else {
            format!(" ORDER BY {}", order.join(", "))
        };
        let mut marker = |n: u64| -> Result<String> {
            let n = i64::try_from(n).map_err(|_| Error::Invalid("paginação fora da faixa"))?;
            Ok(q.bind(params, Value::I64(n)))
        };
        match self.root.db.dialect() {
            Dialect::Postgres => {
                if let Some(n) = q.limit {
                    sql.push_str(&format!(" LIMIT {}", marker(n)?));
                }
                if q.offset != 0 {
                    sql.push_str(&format!(" OFFSET {}", marker(q.offset)?));
                }
            }
            Dialect::Oracle => {
                if q.offset != 0 {
                    sql.push_str(&format!(" OFFSET {} ROWS", marker(q.offset)?));
                }
                if let Some(n) = q.limit {
                    sql.push_str(&format!(" FETCH NEXT {} ROWS ONLY", marker(n)?));
                }
            }
        }
        Ok(sql)
    }

    fn render(&self, fields: Option<&[&str]>) -> Result<Statement> {
        if self.root.lock || self.root.allow_all || !self.root.preloads.is_empty() {
            return Err(Error::Invalid(
                "junção ou subconsulta não aceita bloqueio, allow_all ou preload",
            ));
        }
        let (from, sources) = self.render_from()?;
        let (selection, columns) = if let Some(fields) = fields {
            if fields.is_empty() {
                return Err(Error::Invalid("projeção vazia"));
            }
            let mut projected = Vec::with_capacity(fields.len());
            let mut columns = Vec::with_capacity(fields.len());
            for (i, field) in fields.iter().enumerate() {
                let (name, col) = resolve(&sources, field)?;
                projected.push(format!("{name} AS c{i}"));
                columns.push(col.kind);
            }
            (projected.join(", "), columns)
        } else {
            ("COUNT(*)".into(), vec![Kind::I64])
        };
        let mut params = vec![];
        let filters = self.filters(&sources, &mut params)?;
        let suffix = self.suffix(&sources, &mut params, fields.is_none())?;
        Ok(Statement::new(
            format!("SELECT {selection}{from}{filters}{suffix}"),
            params,
            columns,
        ))
    }

    pub fn select_sql(&self) -> Result<Statement> {
        let fields = M::COLUMNS.iter().map(|c| c.name).collect::<Vec<_>>();
        self.project_sql(&fields)
    }
    pub fn project_sql(&self, fields: &[&str]) -> Result<Statement> {
        self.render(Some(fields))
    }
    pub async fn project(self, fields: &[&str]) -> Result<Vec<Vec<Value>>> {
        Ok(self.root.db.run(self.project_sql(fields)?).await?.rows)
    }
    /// Devolve um modelo raiz por linha da consulta, inclusive correspondências repetidas.
    pub async fn find(self) -> Result<Vec<M>> {
        let rows = self.root.db.run(self.select_sql()?).await?.rows;
        rows.iter()
            .map(|row| {
                let mut model = M::from_row(row)?;
                if let Some(hooks) = M::HOOKS
                    && let Err(e) = (hooks.after_find)(&mut model)
                {
                    self.root.db.mark_failed();
                    return Err(e);
                }
                Ok(model)
            })
            .collect()
    }
    /// Conta as linhas da junção antes da paginação.
    pub async fn count(self) -> Result<i64> {
        self.total_matching().await
    }
    /// Cada linha da junção conta para a paginação, inclusive raízes repetidas.
    pub async fn paginate(mut self, page: u64, per_page: u64) -> Result<super::Page<M>> {
        self.root.set_page(page, per_page)?;
        let total = u64::try_from(self.total_matching().await?).map_err(|_| Error::Decode)?;
        let items = if self.root.offset >= total {
            Vec::new()
        } else {
            self.find().await?
        };
        Ok(super::Page {
            items,
            page,
            per_page,
            total,
            total_pages: total.div_ceil(per_page),
        })
    }

    async fn total_matching(&self) -> Result<i64> {
        let out = self.root.db.run(self.render(None)?).await?;
        if let [row] = out.rows.as_slice()
            && let [Value::I64(total)] = row.as_slice()
        {
            return Ok(*total);
        }
        Err(Error::Decode)
    }
}
