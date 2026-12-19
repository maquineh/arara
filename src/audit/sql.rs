use super::{AuditRequest, now, valid_label};
use crate::orm::{
    Database, Error, Executor, Model, Result, Schema, Transaction, automigrate::Plan,
};
use serde::Serialize;

/// Registro visível somente após commit da transação do recurso.
#[derive(Model, Debug, Serialize)]
#[arara(table = "arara_audit")]
#[non_exhaustive]
pub struct AuditEntry {
    pub id: String,
    pub request_id: String,
    pub created_ms: i64,
    pub tenant_id: String,
    pub actor_id: String,
    pub http_method: String,
    pub action_name: String,
    pub resource_name: String,
    pub record_id: i64,
    pub outcome: String,
}

/// Destino da trilha SQL de um tenant.
#[derive(Clone)]
pub struct AuditLog {
    db: Database,
    tenant: String,
    schema: Option<Schema>,
}

impl AuditLog {
    /// Configure apenas a partir do mapeamento de tenants da aplicação.
    pub fn new(db: Database, tenant: &str, schema: Option<&str>) -> Result<Self> {
        if !valid_label(tenant) {
            return Err(Error::Invalid("tenant de auditoria inválido"));
        }
        let schema = schema.map(|name| db.schema(name)).transpose()?;
        Ok(Self {
            db,
            tenant: tenant.to_owned(),
            schema,
        })
    }

    pub fn tenant(&self) -> &str {
        &self.tenant
    }

    pub(super) fn schema_name(&self) -> Option<&str> {
        self.schema.as_ref().map(Schema::name)
    }

    /// Mostra alterações aditivas sem executar DDL.
    pub async fn plan(&self) -> Result<Plan> {
        match &self.schema {
            Some(schema) => schema.plan_migration::<AuditEntry>().await,
            None => self.db.plan_migration::<AuditEntry>().await,
        }
    }

    /// Execute antes de servir requisições e fora da transação de negócio.
    pub async fn migrate(&self) -> Result<Plan> {
        match &self.schema {
            Some(schema) => schema.auto_migrate::<AuditEntry>().await,
            None => self.db.auto_migrate::<AuditEntry>().await,
        }
    }
}

impl AuditRequest {
    /// Registra uma alteração no mesmo schema e transação do objeto.
    /// As ações aceitas são `created`, `updated` e `deleted`. Use apenas um
    /// nome estático de recurso e uma chave técnica da entidade.
    /// Se falhar, invalida a transação mesmo que o chamador ignore o erro.
    pub async fn record(
        &self,
        tx: &Transaction,
        action: &'static str,
        resource: &'static str,
        id: i64,
    ) -> Result<()> {
        let result = self.insert(tx, action, resource, id).await;
        if result.is_err() {
            tx.mark_failed();
        }
        result
    }

    async fn insert(
        &self,
        tx: &Transaction,
        action: &str,
        resource: &str,
        record_id: i64,
    ) -> Result<()> {
        let identity = self
            .identity
            .get()
            .ok_or(Error::Invalid("identidade de auditoria ausente"))?;
        let log = self
            .registry
            .logs
            .get(&identity.tenant_id)
            .ok_or(Error::Invalid("destino de auditoria ausente"))?;
        if tx.schema_name() != log.schema_name() || tx.dialect() != log.db.dialect() {
            return Err(Error::Invalid("transação fora do escopo de auditoria"));
        }
        if !matches!(action, "created" | "updated" | "deleted")
            || resource.len() > 128
            || !resource.split('/').all(valid_label)
        {
            return Err(Error::Invalid("ação ou recurso de auditoria inválido"));
        }
        tx.model::<AuditEntry>()
            .create(&AuditEntry {
                id: format!("{:032x}", rand::random::<u128>()),
                request_id: self.request_id.clone(),
                created_ms: now(),
                tenant_id: identity.tenant_id.clone(),
                actor_id: identity.actor_id.clone(),
                http_method: self.method.to_owned(),
                action_name: action.to_owned(),
                resource_name: resource.to_owned(),
                record_id,
                outcome: "committed".into(),
            })
            .await?;
        Ok(())
    }
}
