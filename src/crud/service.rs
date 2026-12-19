//! Serviço usado pelos controllers gerados e por handlers personalizados.
use super::Crud;
use crate::{
    orm::{self, Database, Model, Page, Query, Schema},
    tenant::Tenant,
};

/// Ao montar o serviço multi-tenant, retenha somente o schema autorizado.
#[derive(Clone)]
pub struct CrudService(Source);

#[derive(Clone)]
enum Source {
    Default(Database),
    Tenant(Schema),
}

impl CrudService {
    pub fn new(db: &Database, tenant: &Tenant) -> orm::Result<Self> {
        Ok(Self(match tenant.schema() {
            None => Source::Default(db.clone()),
            Some(name) => Source::Tenant(db.schema(name)?),
        }))
    }

    pub fn model<M: Model>(&self) -> Query<'_, M> {
        match &self.0 {
            Source::Default(db) => db.model::<M>(),
            Source::Tenant(schema) => schema.model::<M>(),
        }
    }

    pub async fn list<M: Crud>(&self, page: u64, size: u64) -> orm::Result<Page<M>> {
        self.model::<M>().order_by("id").paginate(page, size).await
    }

    pub async fn get<M: Crud>(&self, id: i64) -> orm::Result<M> {
        self.model::<M>().get(id).await?.ok_or(orm::Error::NotFound)
    }

    pub async fn create<M: Crud>(&self, data: M::Input) -> orm::Result<M> {
        self.model::<M>().create(&M::from_input(0, data)).await
    }

    pub async fn update<M: Crud>(&self, id: i64, data: M::Input) -> orm::Result<M> {
        let item = M::from_input(id, data);
        changed(self.model::<M>().save(&item).await?)?;
        Ok(item)
    }

    pub async fn delete<M: Crud>(&self, id: i64) -> orm::Result<()> {
        changed(self.model::<M>().filter("id", id).delete().await?)
    }
}

fn changed(rows: u64) -> orm::Result<()> {
    match rows {
        1 => Ok(()),
        0 => Err(orm::Error::NotFound),
        _ => Err(orm::Error::Decode),
    }
}
