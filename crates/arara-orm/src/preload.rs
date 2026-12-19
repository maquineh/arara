//! Planos de relacionamento reutilizáveis. Cada etapa trabalha sobre
//! todas as linhas de origem antes de carregar a etapa seguinte.
use crate::{Executor, Model, Result, relation};
use std::{future::Future, pin::Pin, sync::Arc};

type LoadFuture<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
pub(crate) type Load<M> =
    Arc<dyn for<'a> Fn(&'a dyn Executor, &'a mut [M]) -> LoadFuture<'a> + Send + Sync>;

/// Plano tipado para [`Query::preload`](crate::Query::preload).
///
/// Métodos com o sufixo `_with` aceitam um subplano para o modelo
/// relacionado. Métodos sem o sufixo encerram um ramo. Para reutilizar
/// o plano em consultas diferentes, use `clone()`.
#[must_use]
pub struct Preload<M: Model> {
    pub(crate) steps: Vec<Load<M>>,
}

impl<M: Model> Default for Preload<M> {
    fn default() -> Self {
        Self::new()
    }
}

// A origem não precisa implementar Clone. Somente as funções de
// carregamento são compartilhadas, nunca o resultado da consulta.
impl<M: Model> Clone for Preload<M> {
    fn clone(&self) -> Self {
        Self {
            steps: self.steps.clone(),
        }
    }
}

impl<M: Model> Preload<M> {
    /// Inicializa um plano vazio.
    pub fn new() -> Self {
        Self { steps: Vec::new() }
    }

    /// Carrega os relacionamentos de uma fatia de modelos já existentes.
    /// Em caso de erro, os ramos anteriores podem estar preenchidos.
    pub async fn apply(&self, db: &dyn Executor, rows: &mut [M]) -> Result<()> {
        if !rows.is_empty() {
            for load in &self.steps {
                load(db, rows).await?;
            }
        }
        Ok(())
    }

    /// Carrega uma coleção de filhos na chave estrangeira indicada.
    pub fn has_many<C: Model + Clone>(
        self,
        foreign_key: &'static str,
        put: fn(&mut M, Vec<C>),
    ) -> Self {
        self.has_many_with(foreign_key, put, Preload::new())
    }

    /// Carrega os filhos e os relacionamentos de todos os filhos em lote.
    pub fn has_many_with<C: Model + Clone>(
        mut self,
        foreign_key: &'static str,
        put: fn(&mut M, Vec<C>),
        nested: Preload<C>,
    ) -> Self {
        self.steps.push(Arc::new(move |db, parents| {
            let nested = nested.clone();
            Box::pin(async move {
                let groups = relation::has_many_with(db, parents, foreign_key, &nested).await?;
                for (parent, rows) in parents.iter_mut().zip(groups) {
                    put(parent, rows);
                }
                Ok(())
            })
        }));
        self
    }

    /// Carrega no máximo um filho por origem, exigindo unicidade.
    pub fn has_one<C: Model + Clone>(
        self,
        foreign_key: &'static str,
        put: fn(&mut M, Option<C>),
    ) -> Self {
        self.has_one_with(foreign_key, put, Preload::new())
    }

    /// Aplica o subplano aos filhos da relação um para um.
    pub fn has_one_with<C: Model + Clone>(
        mut self,
        foreign_key: &'static str,
        put: fn(&mut M, Option<C>),
        nested: Preload<C>,
    ) -> Self {
        self.steps.push(Arc::new(move |db, parents| {
            let nested = nested.clone();
            Box::pin(async move {
                let groups = relation::has_one_with(db, parents, foreign_key, &nested).await?;
                for (parent, child) in parents.iter_mut().zip(groups) {
                    put(parent, child);
                }
                Ok(())
            })
        }));
        self
    }

    /// Carrega o pai a partir de uma coluna da origem.
    pub fn belongs_to<P: Model + Clone>(
        self,
        foreign_key: &'static str,
        put: fn(&mut M, Option<P>),
    ) -> Self {
        self.belongs_to_with(foreign_key, put, Preload::new())
    }

    /// Aplica o subplano aos pais distintos antes de distribuí-los.
    pub fn belongs_to_with<P: Model + Clone>(
        mut self,
        foreign_key: &'static str,
        put: fn(&mut M, Option<P>),
        nested: Preload<P>,
    ) -> Self {
        self.steps.push(Arc::new(move |db, children| {
            let nested = nested.clone();
            Box::pin(async move {
                let groups = relation::belongs_to_with(db, children, foreign_key, &nested).await?;
                for (child, parent) in children.iter_mut().zip(groups) {
                    put(child, parent);
                }
                Ok(())
            })
        }));
        self
    }

    /// Carrega os destinos pela tabela de ligação `J`.
    pub fn many_to_many<J: Model, T: Model + Clone>(
        self,
        source: &'static str,
        target: &'static str,
        put: fn(&mut M, Vec<T>),
    ) -> Self {
        self.many_to_many_with::<J, T>(source, target, put, Preload::new())
    }

    /// Carrega primeiro a ligação, depois os destinos distintos e suas relações.
    pub fn many_to_many_with<J: Model, T: Model + Clone>(
        mut self,
        source: &'static str,
        target: &'static str,
        put: fn(&mut M, Vec<T>),
        nested: Preload<T>,
    ) -> Self {
        self.steps.push(Arc::new(move |db, parents| {
            let nested = nested.clone();
            Box::pin(async move {
                let groups =
                    relation::many_to_many_with::<M, J, T>(db, parents, source, target, &nested)
                        .await?;
                for (parent, rows) in parents.iter_mut().zip(groups) {
                    put(parent, rows);
                }
                Ok(())
            })
        }));
        self
    }
}
