//! Escopo de schema na consulta, sem alterar o estado da conexão do pool.
use crate::{
    Database, Dialect, Error, Executor, Model, Outcome, Query, Result, Statement, Transaction,
};
use async_trait::async_trait;
use std::sync::Arc;

/// Aplique apenas esquemas configurados pela aplicação e já autorizados.
/// Nomes de modelos devem ser simples, sem prefixo. SQL bruto é responsabilidade
/// do chamador e não é reescrito nem interpretado pelo ORM.
#[derive(Clone)]
pub struct Schema {
    pool: Database,
    name: Arc<str>,
}

impl Database {
    /// Qualifica as tabelas geradas nas duas famílias de bancos. O pool
    /// continua compartilhado entre os diferentes escopos.
    pub fn schema(&self, name: &str) -> Result<Schema> {
        if !crate::query::identifier(name) {
            return Err(Error::Invalid(
                "schema deve ser um identificador SQL simples",
            ));
        }
        Ok(Schema {
            pool: self.clone(),
            name: Arc::from(name),
        })
    }
}

impl Schema {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn model<M: Model>(&self) -> Query<'_, M> {
        Query::new(self)
    }

    pub async fn begin(&self) -> Result<Transaction> {
        let mut tx = self.pool.begin().await?;
        tx.schema = Some(self.name.clone());
        Ok(tx)
    }

    pub async fn transaction<T>(
        &self,
        work: impl AsyncFnOnce(&Transaction) -> Result<T>,
    ) -> Result<T> {
        let tx = self.begin().await?;
        let result = work(&tx).await;
        tx.finish_work(result).await
    }
}

#[async_trait]
impl Executor for Schema {
    fn dialect(&self) -> Dialect {
        self.pool.dialect()
    }
    fn schema_name(&self) -> Option<&str> {
        Some(&self.name)
    }
    async fn begin_unit(&self) -> Result<Transaction> {
        self.begin().await
    }
    async fn run(&self, stmt: Statement) -> Result<Outcome> {
        self.pool.run(stmt).await
    }
}
