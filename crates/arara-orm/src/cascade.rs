//! Gravação explícita de um pai, seus dependentes e novos vínculos.
//! Nenhum filho ausente na entrada é removido ou desvinculado.

use crate::{Error, Executor, Model, Query, Result, database::Unit, relation::KeyColumn};
use async_trait::async_trait;
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
enum Mode {
    Create,
    Save,
}

#[async_trait]
trait Association<P: Model>: Send + Sync {
    async fn write(&self, db: &dyn Executor, parent: &P, mode: Mode) -> Result<()>;
}

/// Plano consumido por [`create`](Self::create) ou [`save`](Self::save).
/// As associações usam os mesmos escopos, hooks e transação do pai.
/// Para obter os filhos com IDs gerados, consulte novamente com preload.
#[must_use]
pub struct Cascade<'a, P: Model> {
    db: &'a dyn Executor,
    parent: &'a P,
    branches: Vec<Box<dyn Association<P> + 'a>>,
}

impl<'a, P: Model> Cascade<'a, P> {
    /// Inicia um plano sem associações. Aceita uma base ou transação.
    pub fn new(db: &'a dyn Executor, parent: &'a P) -> Self {
        Self {
            db,
            parent,
            branches: Vec::new(),
        }
    }

    /// Associa um único dependente. Defina UNIQUE na FK no banco.
    pub fn has_one<C: Model>(self, foreign_key: &'a str, child: &'a C) -> Self {
        self.has_many(foreign_key, std::slice::from_ref(child))
    }

    /// Propaga a chave do pai à coluna indicada em cada filho.
    pub fn has_many<C: Model>(mut self, foreign_key: &'a str, rows: &'a [C]) -> Self {
        self.branches.push(Box::new(Children { foreign_key, rows }));
        self
    }

    /// Inclui vínculos novos com destinos existentes e ativos. A função monta
    /// o modelo de ligação com as duas chaves e os atributos adicionais.
    pub fn many_to_many<T: Model, J: Model>(
        mut self,
        parent_key: &'a str,
        target_key: &'a str,
        targets: &'a [T],
        factory: impl Fn(&P, &T) -> J + Send + Sync + 'a,
    ) -> Self {
        self.branches.push(Box::new(Links {
            parent_key,
            target_key,
            targets,
            factory,
        }));
        self
    }

    /// Insere primeiro o pai, depois os ramos na ordem de declaração.
    /// O resultado contém a chave gerada. A entrada não é modificada.
    pub async fn create(self) -> Result<P> {
        let unit = Unit::begin(self.db).await?;
        let db = unit.executor();
        let result = async {
            let parent = Query::new(db).create(self.parent).await?;
            for branch in &self.branches {
                branch.write(db, &parent, Mode::Create).await?;
            }
            Ok(parent)
        }
        .await;
        unit.finish(result).await
    }

    /// Atualiza pai e dependentes já existentes. Uma linha ausente, excluída
    /// ou pertencente a outro pai aborta a operação inteira. Vínculos N:N
    /// fornecidos são inclusões explícitas, sem substituição da coleção.
    pub async fn save(self) -> Result<()> {
        let unit = Unit::begin(self.db).await?;
        let db = unit.executor();
        let result = async {
            if Query::new(db).save(self.parent).await? != 1 {
                return Err(Error::NotFound);
            }
            for branch in &self.branches {
                branch.write(db, self.parent, Mode::Save).await?;
            }
            Ok(())
        }
        .await;
        unit.finish(result).await
    }
}

fn foreign<M: Model>(name: &str, key: KeyColumn) -> Result<KeyColumn> {
    let fk = KeyColumn::foreign::<M>(name, key)?;
    if fk.index == M::PRIMARY_KEY {
        return Err(Error::Relation(
            "a cascata exige chave estrangeira distinta da primária",
        ));
    }
    Ok(fk)
}

struct Children<'a, C> {
    foreign_key: &'a str,
    rows: &'a [C],
}

#[async_trait]
impl<P: Model, C: Model> Association<P> for Children<'_, C> {
    async fn write(&self, db: &dyn Executor, parent: &P, mode: Mode) -> Result<()> {
        let pk = KeyColumn::primary::<P>()?;
        let fk = foreign::<C>(self.foreign_key, pk)?;
        let owner = pk.required(parent)?;
        let mut batch = Vec::with_capacity(self.rows.len().min(500));
        for chunk in self.rows.chunks(500) {
            for child in chunk {
                let mut values = child.values();
                *values.get_mut(fk.index).ok_or(Error::Decode)? = owner.bind();
                let prepared = C::from_row(&values)?;
                if matches!(mode, Mode::Create) {
                    batch.push(prepared);
                } else {
                    let scoped = || Query::<C>::new(db).filter(self.foreign_key, owner.bind());
                    // O filtro adicional impede trocar a associação de um filho
                    // existente apenas por conhecer a sua chave primária.
                    if scoped().save(&prepared).await? != 1 {
                        return Err(Error::NotFound);
                    }
                    if C::HOOKS.is_some() {
                        let key = KeyColumn::primary::<C>()?.required(&prepared)?;
                        if scoped()
                            .filter(C::COLUMNS[C::PRIMARY_KEY].name, key.bind())
                            .count()
                            .await?
                            != 1
                        {
                            return Err(Error::Relation("hook alterou o vínculo do filho"));
                        }
                    }
                }
            }
            if !batch.is_empty() {
                let inserted = Query::new(db).create_in_batches(&batch, 500).await?;
                for row in &inserted {
                    if fk.required(row)? != owner {
                        return Err(Error::Relation("hook alterou o vínculo do filho"));
                    }
                }
                batch.clear();
            }
        }
        Ok(())
    }
}

struct Links<'a, T, F> {
    parent_key: &'a str,
    target_key: &'a str,
    targets: &'a [T],
    factory: F,
}

#[async_trait]
impl<P: Model, T: Model, J: Model, F> Association<P> for Links<'_, T, F>
where
    F: Fn(&P, &T) -> J + Send + Sync,
{
    async fn write(&self, db: &dyn Executor, parent: &P, _: Mode) -> Result<()> {
        let pk = KeyColumn::primary::<P>()?;
        let tk = KeyColumn::primary::<T>()?;
        let left = foreign::<J>(self.parent_key, pk)?;
        let right = foreign::<J>(self.target_key, tk)?;
        if left.index == right.index {
            return Err(Error::Relation("o vínculo exige duas chaves distintas"));
        }
        let owner = pk.required(parent)?;
        let mut unique = BTreeSet::new();
        for row in self.targets {
            if !unique.insert(tk.required(row)?) {
                return Err(Error::Relation("destino repetido na associação"));
            }
        }
        // Bloqueie destinos ativos em ordem de chave antes dos INSERTs.
        // O FOR UPDATE usa a conexão da operação e dispensa paginação.
        let target_id = T::COLUMNS[T::PRIMARY_KEY].name;
        let ids: Vec<_> = unique.into_iter().map(|id| id.bind()).collect();
        for chunk in ids.chunks(900) {
            let found = Query::<T>::new(db)
                .filter_in(target_id, chunk.iter().cloned())
                .order_by(target_id)
                .for_update()
                .project(&[target_id])
                .await?;
            if found.len() != chunk.len() {
                return Err(Error::NotFound);
            }
        }
        for chunk in self.targets.chunks(500) {
            let mut rows = Vec::with_capacity(chunk.len());
            let check = |link: &J, target: &T| -> Result<()> {
                if left.required(link)? != owner || right.required(link)? != tk.required(target)? {
                    return Err(Error::Relation(
                        "vínculo com chaves diferentes da origem ou destino",
                    ));
                }
                Ok(())
            };
            for target in chunk {
                let row = (self.factory)(parent, target);
                check(&row, target)?;
                rows.push(row);
            }
            let inserted = Query::new(db).create_in_batches(&rows, 500).await?;
            for (link, target) in inserted.iter().zip(chunk) {
                check(link, target)?;
            }
        }
        Ok(())
    }
}
