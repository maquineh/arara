//! Serviço usado pelos controllers gerados e por handlers personalizados.
use super::Crud;
use crate::{
    orm::{self, Database, Model, Page, Query, Schema},
    tenant::Tenant,
};

/// Ao montar o serviço multi-tenant, retenha somente o schema autorizado.
#[derive(Clone)]
pub struct CrudService {
    source: Source,
    #[cfg(feature = "outbox")]
    outbox: Option<crate::outbox::Outbox>,
}

#[derive(Clone)]
enum Source {
    Default(Database),
    Tenant(Schema),
}

impl CrudService {
    pub fn new(db: &Database, tenant: &Tenant) -> orm::Result<Self> {
        Ok(Self {
            source: match tenant.schema() {
                None => Source::Default(db.clone()),
                Some(name) => Source::Tenant(db.schema(name)?),
            },
            #[cfg(feature = "outbox")]
            outbox: None,
        })
    }

    #[cfg(feature = "outbox")]
    pub(super) fn with_dispatcher(
        mut self,
        dispatcher: &crate::outbox::Dispatcher,
        tenant: &Tenant,
    ) -> orm::Result<Self> {
        self.outbox = Some(dispatcher.for_tenant(tenant)?);
        Ok(self)
    }

    pub fn model<M: Model>(&self) -> Query<'_, M> {
        match &self.source {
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
        let item = M::from_input(0, data);
        #[cfg(feature = "outbox")]
        if let Some(queue) = &self.outbox {
            return queue
                .transaction(async |tx| {
                    let saved = tx.model::<M>().create(&item).await?;
                    let id = match saved.values().get(M::PRIMARY_KEY) {
                        Some(orm::Value::I64(id)) => *id,
                        _ => return Err(orm::Error::Decode),
                    };
                    record::<M>(queue, tx, "created", id).await?;
                    Ok(saved)
                })
                .await;
        }
        self.model::<M>().create(&item).await
    }

    pub async fn update<M: Crud>(&self, id: i64, data: M::Input) -> orm::Result<M> {
        let item = M::from_input(id, data);
        #[cfg(feature = "outbox")]
        if let Some(queue) = &self.outbox {
            queue
                .transaction(async |tx| {
                    changed(tx.model::<M>().save(&item).await?)?;
                    record::<M>(queue, tx, "updated", id).await
                })
                .await?;
            return Ok(item);
        }
        changed(self.model::<M>().save(&item).await?)?;
        Ok(item)
    }

    pub async fn delete<M: Crud>(&self, id: i64) -> orm::Result<()> {
        #[cfg(feature = "outbox")]
        if let Some(queue) = &self.outbox {
            return queue
                .transaction(async |tx| {
                    changed(tx.model::<M>().filter("id", id).delete().await?)?;
                    record::<M>(queue, tx, "deleted", id).await
                })
                .await;
        }
        changed(self.model::<M>().filter("id", id).delete().await?)
    }
}

#[cfg(feature = "outbox")]
async fn record<M: Crud>(
    queue: &crate::outbox::Outbox,
    tx: &orm::Transaction,
    action: &str,
    id: i64,
) -> orm::Result<()> {
    let topic = M::RESOURCE.path.trim_start_matches('/');
    let payload = serde_json::json!({"resource":topic,"event":action,"id":id});
    let event = crate::durable::Event::new(queue.tenant(), topic, payload)
        .map_err(|_| orm::Error::Invalid("evento do recurso inválido"))?;
    queue.enqueue(tx, &event).await
}

fn changed(rows: u64) -> orm::Result<()> {
    match rows {
        1 => Ok(()),
        0 => Err(orm::Error::NotFound),
        _ => Err(orm::Error::Decode),
    }
}
