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
    #[cfg(feature = "audit")]
    audit: Option<crate::Inject<crate::audit::AuditRequest>>,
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
            #[cfg(feature = "audit")]
            audit: None,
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

    #[cfg(feature = "audit")]
    pub(super) fn with_audit(
        mut self,
        request: Option<crate::Inject<crate::audit::AuditRequest>>,
    ) -> Self {
        self.audit = request.filter(|request| request.transactional());
        self
    }

    #[cfg(any(feature = "outbox", feature = "audit"))]
    fn transactional(&self) -> bool {
        #[cfg(feature = "outbox")]
        if self.outbox.is_some() {
            return true;
        }
        #[cfg(feature = "audit")]
        if self.audit.is_some() {
            return true;
        }
        false
    }

    #[cfg(any(feature = "outbox", feature = "audit"))]
    async fn transaction<T>(
        &self,
        work: impl AsyncFnOnce(&orm::Transaction) -> orm::Result<T>,
    ) -> orm::Result<T> {
        match &self.source {
            Source::Default(db) => db.transaction(work).await,
            Source::Tenant(schema) => schema.transaction(work).await,
        }
    }

    #[cfg(any(feature = "outbox", feature = "audit"))]
    async fn record<M: Crud>(
        &self,
        tx: &orm::Transaction,
        action: &'static str,
        id: i64,
    ) -> orm::Result<()> {
        let topic = M::RESOURCE.path.trim_start_matches('/');
        #[cfg(feature = "outbox")]
        if let Some(queue) = &self.outbox {
            let payload = serde_json::json!({"resource":topic,"event":action,"id":id});
            let event = crate::durable::Event::new(queue.tenant(), topic, payload)
                .map_err(|_| orm::Error::Invalid("evento do recurso inválido"))?;
            queue.enqueue(tx, &event).await?;
        }
        #[cfg(feature = "audit")]
        if let Some(request) = &self.audit {
            request.record(tx, action, topic, id).await?;
        }
        Ok(())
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
        #[cfg(any(feature = "outbox", feature = "audit"))]
        if self.transactional() {
            return self
                .transaction(async |tx| {
                    let saved = tx.model::<M>().create(&item).await?;
                    let id = match saved.values().get(M::PRIMARY_KEY) {
                        Some(orm::Value::I64(id)) => *id,
                        _ => return Err(orm::Error::Decode),
                    };
                    self.record::<M>(tx, "created", id).await?;
                    Ok(saved)
                })
                .await;
        }
        self.model::<M>().create(&item).await
    }

    pub async fn update<M: Crud>(&self, id: i64, data: M::Input) -> orm::Result<M> {
        let item = M::from_input(id, data);
        #[cfg(any(feature = "outbox", feature = "audit"))]
        if self.transactional() {
            self.transaction(async |tx| {
                changed(tx.model::<M>().save(&item).await?)?;
                self.record::<M>(tx, "updated", id).await
            })
            .await?;
            return Ok(item);
        }
        changed(self.model::<M>().save(&item).await?)?;
        Ok(item)
    }

    pub async fn delete<M: Crud>(&self, id: i64) -> orm::Result<()> {
        #[cfg(any(feature = "outbox", feature = "audit"))]
        if self.transactional() {
            return self
                .transaction(async |tx| {
                    changed(tx.model::<M>().filter("id", id).delete().await?)?;
                    self.record::<M>(tx, "deleted", id).await
                })
                .await;
        }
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
