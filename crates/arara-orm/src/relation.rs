//! Carregamento de relações em lote. Cada posição da saída corresponde à
//! mesma posição dos registros de origem, inclusive quando há chaves repetidas.
//! Os métodos aceitam um banco ou uma transação como executor.

use crate::{Column, Error, Executor, Kind, Model, Preload, Query, Result, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

// Mantém a mesma estratégia nos dois bancos e deixa espaço para outros
// parâmetros mesmo em ambientes que limitam IN a 1.000 expressões.
const BATCH: usize = 900;

#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Key {
    Uuid(crate::Uuid),
    I32(i32),
    I64(i64),
    Text(String),
}

impl Key {
    pub(crate) fn bind(&self) -> Value {
        match self {
            Self::Uuid(v) => Value::Uuid(*v),
            Self::I32(v) => Value::I32(*v),
            Self::I64(v) => Value::I64(*v),
            Self::Text(v) => Value::Text(v.clone()),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct KeyColumn {
    pub(crate) index: usize,
    column: &'static Column,
}

impl KeyColumn {
    fn at<M: Model>(index: usize) -> Result<Self> {
        let column = M::COLUMNS
            .get(index)
            .ok_or(Error::Relation("coluna de relação inexistente"))?;
        if !matches!(column.kind, Kind::I32 | Kind::I64 | Kind::Text | Kind::Uuid) {
            return Err(Error::Relation(
                "a relação exige uma chave i32, i64, String ou Uuid",
            ));
        }
        Ok(Self { index, column })
    }

    pub(crate) fn primary<M: Model>() -> Result<Self> {
        let pk = Self::at::<M>(M::PRIMARY_KEY)?;
        if pk.column.nullable {
            return Err(Error::Relation("chave primária opcional"));
        }
        Ok(pk)
    }

    fn named<M: Model>(name: &str) -> Result<Self> {
        let index = M::COLUMNS
            .iter()
            .position(|c| c.name == name)
            .ok_or(Error::Relation("coluna de relação inexistente"))?;
        Self::at::<M>(index)
    }

    pub(crate) fn foreign<M: Model>(name: &str, primary: KeyColumn) -> Result<Self> {
        let fk = Self::named::<M>(name)?;
        if fk.column.kind != primary.column.kind {
            return Err(Error::Relation(
                "tipos incompatíveis entre chave estrangeira e primária",
            ));
        }
        Ok(fk)
    }

    fn key(self, value: Value) -> Result<Option<Key>> {
        match (value, &self.column.kind) {
            (Value::Uuid(v), Kind::Uuid) => Ok(Some(Key::Uuid(v))),
            (Value::I32(v), Kind::I32) => Ok(Some(Key::I32(v))),
            (Value::I64(v), Kind::I64) => Ok(Some(Key::I64(v))),
            (Value::Text(v), Kind::Text) => Ok(Some(Key::Text(v))),
            (Value::Null(kind), _) if self.column.nullable && kind == self.column.kind => Ok(None),
            _ => Err(Error::Relation("valor incompatível com a chave da relação")),
        }
    }

    fn read<M: Model>(self, row: &M) -> Result<Option<Key>> {
        self.key(
            row.values()
                .into_iter()
                .nth(self.index)
                .ok_or(Error::Decode)?,
        )
    }

    pub(crate) fn required<M: Model>(self, row: &M) -> Result<Key> {
        self.read(row)?
            .ok_or(Error::Relation("chave nula na relação"))
    }
}

fn distinct_values<'a>(keys: impl Iterator<Item = &'a Key>) -> Vec<Value> {
    let mut seen = HashSet::new();
    keys.filter(|key| seen.insert(*key))
        .map(Key::bind)
        .collect()
}

enum Cardinality {
    One,
    Many,
}

async fn load<'a, M: Model>(
    db: &dyn Executor,
    column: KeyColumn,
    keys: impl Iterator<Item = &'a Key>,
    nested: &Preload<M>,
    cardinality: Cardinality,
) -> Result<impl Iterator<Item = (Key, M)>> {
    let values = distinct_values(keys);
    let sort = M::COLUMNS
        .get(M::PRIMARY_KEY)
        .ok_or(Error::Relation("chave primária ausente"))?
        .name;
    let mut rows = Vec::new();
    for batch in values.chunks(BATCH) {
        let records = Query::<M>::new(db)
            .filter_in(column.column.name, batch.to_vec())
            .order_by(sort)
            .find()
            .await?;
        rows.extend(records);
    }
    // Valide a cardinalidade antes de buscar os níveis inferiores e
    // preserve a associação original mesmo depois das funções de atribuição.
    let row_keys = rows
        .iter()
        .map(|row| column.required(row))
        .collect::<Result<Vec<_>>>()?;
    if matches!(cardinality, Cardinality::One)
        && row_keys.iter().collect::<HashSet<_>>().len() != row_keys.len()
    {
        return Err(Error::Relation(
            "mais de um registro para uma relação de destino único",
        ));
    }
    // A próxima relação usa os destinos de todos os lotes, antes de
    // cloná-los para os donos. Chaves compartilhadas viram um único bind.
    nested.apply(db, &mut rows).await?;
    Ok(row_keys.into_iter().zip(rows))
}

async fn by_unique<'a, M: Model>(
    db: &dyn Executor,
    unique: KeyColumn,
    keys: impl Iterator<Item = &'a Key>,
    nested: &Preload<M>,
) -> Result<HashMap<Key, M>> {
    Ok(load::<M>(db, unique, keys, nested, Cardinality::One)
        .await?
        .collect())
}

/// Carrega todos os filhos. A chave estrangeira é uma coluna SQL de `Child`.
/// Filhos em ordem de chave primária. Pais sem filhos recebem um vetor vazio.
pub async fn has_many<Parent: Model, Child: Model + Clone>(
    db: &dyn Executor,
    parents: &[Parent],
    foreign_key: &str,
) -> Result<Vec<Vec<Child>>> {
    has_many_with::<Parent, Child>(db, parents, foreign_key, &Preload::new()).await
}

pub(crate) async fn has_many_with<Parent: Model, Child: Model + Clone>(
    db: &dyn Executor,
    parents: &[Parent],
    foreign_key: &str,
    nested: &Preload<Child>,
) -> Result<Vec<Vec<Child>>> {
    let pk = KeyColumn::primary::<Parent>()?;
    let fk = KeyColumn::foreign::<Child>(foreign_key, pk)?;
    let keys = parents
        .iter()
        .map(|p| pk.required(p))
        .collect::<Result<Vec<_>>>()?;
    let mut groups = HashMap::<Key, Vec<Child>>::new();
    for (key, child) in load::<Child>(db, fk, keys.iter(), nested, Cardinality::Many).await? {
        groups.entry(key).or_default().push(child);
    }
    Ok(keys
        .iter()
        .map(|k| groups.get(k).cloned().unwrap_or_default())
        .collect())
}

/// Carrega um filho por pai e falha quando a chave estrangeira aparece
/// mais de uma vez. No banco, crie uma restrição UNIQUE nessa coluna.
pub async fn has_one<Parent: Model, Child: Model + Clone>(
    db: &dyn Executor,
    parents: &[Parent],
    foreign_key: &str,
) -> Result<Vec<Option<Child>>> {
    has_one_with::<Parent, Child>(db, parents, foreign_key, &Preload::new()).await
}

pub(crate) async fn has_one_with<Parent: Model, Child: Model + Clone>(
    db: &dyn Executor,
    parents: &[Parent],
    foreign_key: &str,
    nested: &Preload<Child>,
) -> Result<Vec<Option<Child>>> {
    let pk = KeyColumn::primary::<Parent>()?;
    let fk = KeyColumn::foreign::<Child>(foreign_key, pk)?;
    let keys = parents
        .iter()
        .map(|p| pk.required(p))
        .collect::<Result<Vec<_>>>()?;
    let children = by_unique::<Child>(db, fk, keys.iter(), nested).await?;
    Ok(keys.iter().map(|k| children.get(k).cloned()).collect())
}

/// Carrega o pai de cada filho. A chave estrangeira é uma coluna SQL de
/// `Child`. Uma referência nula ou sem destino visível devolve `None`.
pub async fn belongs_to<Child: Model, Parent: Model + Clone>(
    db: &dyn Executor,
    children: &[Child],
    foreign_key: &str,
) -> Result<Vec<Option<Parent>>> {
    belongs_to_with::<Child, Parent>(db, children, foreign_key, &Preload::new()).await
}

pub(crate) async fn belongs_to_with<Child: Model, Parent: Model + Clone>(
    db: &dyn Executor,
    children: &[Child],
    foreign_key: &str,
    nested: &Preload<Parent>,
) -> Result<Vec<Option<Parent>>> {
    let pk = KeyColumn::primary::<Parent>()?;
    let fk = KeyColumn::foreign::<Child>(foreign_key, pk)?;
    let keys = children
        .iter()
        .map(|c| fk.read(c))
        .collect::<Result<Vec<_>>>()?;
    let parents = by_unique::<Parent>(db, pk, keys.iter().flatten(), nested).await?;
    Ok(keys
        .into_iter()
        .map(|k| k.and_then(|key| parents.get(&key).cloned()))
        .collect())
}

/// Carrega uma relação N:N por meio do modelo `Join`. Os dois nomes são
/// colunas SQL de `Join`, na ordem origem e destino. Os destinos de cada
/// origem são únicos e ordenados por chave primária em memória.
pub async fn many_to_many<Parent: Model, Join: Model, Target: Model + Clone>(
    db: &dyn Executor,
    parents: &[Parent],
    source_key: &str,
    target_key: &str,
) -> Result<Vec<Vec<Target>>> {
    many_to_many_with::<Parent, Join, Target>(db, parents, source_key, target_key, &Preload::new())
        .await
}

pub(crate) async fn many_to_many_with<Parent: Model, Join: Model, Target: Model + Clone>(
    db: &dyn Executor,
    parents: &[Parent],
    source_key: &str,
    target_key: &str,
    nested: &Preload<Target>,
) -> Result<Vec<Vec<Target>>> {
    let source_pk = KeyColumn::primary::<Parent>()?;
    let target_pk = KeyColumn::primary::<Target>()?;
    let source = KeyColumn::foreign::<Join>(source_key, source_pk)?;
    let target = KeyColumn::foreign::<Join>(target_key, target_pk)?;
    distinct(source, target)?;
    let keys = parents
        .iter()
        .map(|p| source_pk.required(p))
        .collect::<Result<Vec<_>>>()?;
    let mut edges = BTreeMap::<Key, BTreeSet<Key>>::new();
    // Não carregar o payload da tabela pivô só para obter o par de chaves.
    for batch in distinct_values(keys.iter()).chunks(BATCH) {
        let links = Query::<Join>::new(db)
            .filter_in(source_key, batch.to_vec())
            .project(&[source_key, target_key])
            .await?;
        for pair in links {
            let [left, right]: [Value; 2] = pair.try_into().map_err(|_| Error::Decode)?;
            let left = source.key(left)?.ok_or(Error::Relation("origem nula"))?;
            let right = target.key(right)?.ok_or(Error::Relation("destino nulo"))?;
            edges.entry(left).or_default().insert(right);
        }
    }
    let targets = by_unique::<Target>(db, target_pk, edges.values().flatten(), nested).await?;
    Ok(keys
        .iter()
        .map(|owner| {
            edges
                .get(owner)
                .into_iter()
                .flatten()
                .filter_map(|target_id| targets.get(target_id).cloned())
                .collect()
        })
        .collect())
}

fn distinct(a: KeyColumn, b: KeyColumn) -> Result<()> {
    if a.index == b.index {
        return Err(Error::Relation(
            "uma relação N:N precisa de duas colunas distintas",
        ));
    }
    Ok(())
}

/// Insere o vínculo, preservando atributos extras do modelo da tabela pivô.
/// Uma restrição UNIQUE na origem e no destino em conjunto evita duplicatas.
pub async fn attach<Join: Model>(db: &dyn Executor, link: &Join) -> Result<Join> {
    Query::<Join>::new(db).create(link).await
}

/// Remove somente os vínculos entre as duas chaves informadas. Nenhuma
/// entidade nas tabelas de origem e destino é alterada.
pub async fn detach<Join: Model>(
    db: &dyn Executor,
    source_key: &str,
    source_id: impl Into<Value>,
    target_key: &str,
    target_id: impl Into<Value>,
) -> Result<u64> {
    let source = KeyColumn::named::<Join>(source_key)?;
    let target = KeyColumn::named::<Join>(target_key)?;
    distinct(source, target)?;
    let (from, to) = (source_id.into(), target_id.into());
    if matches!(from, Value::Null(_)) || matches!(to, Value::Null(_)) {
        return Err(Error::Relation("chave nula na remoção de vínculo"));
    }
    // O builder verifica o tipo da coluna e o intervalo de cada inteiro.
    Query::<Join>::new(db)
        .filter(source_key, from)
        .filter(target_key, to)
        .delete()
        .await
}
