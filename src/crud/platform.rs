//! Integrações optativas do comando serve. DDL só nos comandos plan/migrate.
use super::{Database, Keycloak, Result, Tenant};
use crate::{
    App,
    admin::Admin,
    audit::{Audit, AuditLog},
    cqrs::{EventStore, EventStores},
    discovery::Discovery,
    durable::DurableBus,
    flags::Flags,
    gateway::Gateway,
    grpc::{Grpc, Running},
    outbox::{Dispatcher, Outbox},
    saga::SagaStore,
};
use std::time::Duration;
use tokio::time::timeout;

pub(super) struct Platform {
    audit: Option<Audit>,
    gateway: Option<Gateway>,
    grpc: Option<Running>,
    durable: Option<DurableBus>,
    dispatcher: Option<Dispatcher>,
    sagas: Option<SagaStore>,
    stores: Option<EventStores>,
    single: Option<EventStore>,
    flags: Flags,
}

/// O mesmo conjunto de tabelas é verificado e usado em tempo de execução.
pub(super) struct Storage {
    audits: Vec<AuditLog>,
    boxes: Vec<Outbox>,
    stores: Vec<EventStore>,
    shared: Option<SagaStore>,
    single: bool,
}

impl Storage {
    pub(super) fn new(db: &Database, targets: &[Tenant]) -> Result<Self> {
        let mut audits = vec![];
        let audit = super::flag("ARARA_AUDIT")?;
        let mut boxes = vec![];
        let mut stores = vec![];
        let outbox = super::flag("ARARA_OUTBOX")?;
        let events = super::flag("ARARA_EVENT_STORE")?;
        for tenant in targets {
            if audit {
                audits.push(AuditLog::new(db.clone(), tenant.id(), tenant.schema())?);
            }
            if outbox {
                boxes.push(Outbox::new(db.clone(), tenant.id(), tenant.schema())?);
            }
            if events {
                stores.push(EventStore::new(db.clone(), tenant.id(), tenant.schema())?);
            }
        }
        Ok(Self {
            audits,
            boxes,
            stores,
            shared: SagaStore::from_sql_env(db.clone())?,
            single: targets.len() == 1 && targets[0].schema().is_none(),
        })
    }

    pub(super) async fn prepare(&self, command: &str) -> Result<bool> {
        let mut pending = false;
        let apply = command == "migrate";
        for log in &self.audits {
            pending |= super::check_plan(
                command,
                if apply {
                    log.migrate().await?
                } else {
                    log.plan().await?
                },
            )?;
        }
        for queue in &self.boxes {
            pending |= super::check_plan(
                command,
                if apply {
                    queue.migrate().await?
                } else {
                    queue.plan().await?
                },
            )?;
        }
        for store in &self.stores {
            pending |= super::check_plan(
                command,
                if apply {
                    store.migrate().await?
                } else {
                    store.plan().await?
                },
            )?;
        }
        if let Some(journal) = &self.shared {
            pending |= super::check_plan(
                command,
                if apply {
                    journal.migrate().await?
                } else {
                    journal.plan().await?
                },
            )?;
        }
        Ok(pending)
    }
}

impl Platform {
    pub(super) async fn start(
        title: &str,
        auth: Option<Keycloak>,
        discovery: Option<Discovery>,
        storage: Storage,
    ) -> Result<Self> {
        let Storage {
            audits,
            boxes,
            stores,
            shared,
            single,
        } = storage;
        let audit = if audits.is_empty() {
            None
        } else {
            Some(Audit::from_env(audits)?)
        };
        let single = if single {
            stores.first().cloned()
        } else {
            None
        };
        let stores = if stores.is_empty() {
            None
        } else {
            Some(EventStores::new(stores)?)
        };
        let gateway = Gateway::from_env(auth, discovery)?;
        let flags = match &gateway {
            Some(g) => g.flags().clone(),
            None => Flags::from_env()?,
        };
        let grpc = Grpc::from_env(title)?;
        let durable = DurableBus::from_env_for(title).await?;
        if !boxes.is_empty() && durable.is_none() {
            return Err("ARARA_OUTBOX=1 exige ARARA_DURABLE_BACKEND em serve".into());
        }
        let sagas = match shared {
            Some(s) => Some(s),
            None => SagaStore::from_env().await?,
        };
        let grpc = match grpc {
            Some(server) => Some(server.start().await?),
            None => None,
        };
        let dispatcher = match &durable {
            Some(bus) if !boxes.is_empty() => Some(Dispatcher::spawn(boxes, bus.clone())?),
            _ => None,
        };
        Ok(Self {
            audit,
            gateway,
            grpc,
            durable,
            dispatcher,
            sagas,
            stores,
            single,
            flags,
        })
    }

    pub(super) fn install(&self, mut app: App, mut panel: Option<Admin>) -> (App, Option<Admin>) {
        if let Some(audit) = &self.audit {
            app = audit.install(app);
        }
        app = app.service(self.flags.clone());
        if let Some(stores) = &self.stores {
            app = app.service(stores.clone());
        }
        if let Some(store) = &self.single {
            app = app.service(store.clone());
        }
        if let Some(gateway) = &self.gateway {
            app = app.service(gateway.clone()).merge(gateway.router());
            panel = panel.map(|admin| admin.gateway(gateway.clone()));
        }
        if let Some(server) = &self.grpc {
            app = app.service(server.monitor());
            panel = panel.map(|admin| admin.grpc(server.monitor()));
        }
        if let Some(bus) = &self.durable {
            app = app.service(bus.clone());
            panel = panel.map(|admin| admin.durable(bus.clone()));
        }
        if let Some(dispatch) = &self.dispatcher {
            app = app.service(dispatch.clone());
            panel = panel.map(|admin| admin.outbox(dispatch.clone()));
        }
        if let Some(store) = &self.sagas {
            app = app.service(store.clone());
            panel = panel.map(|admin| admin.sagas(store.clone()));
        }
        (app, panel)
    }

    pub(super) async fn shutdown(self) {
        if let Some(grpc) = self.grpc
            && !matches!(
                timeout(Duration::from_secs(4), grpc.shutdown()).await,
                Ok(Ok(()))
            )
        {
            tracing::warn!("gRPC não encerrou normalmente");
        }
        // O relay precisa terminar antes de fechar o produtor. Em caso de
        // interrupção a reserva de entrega expira e outra réplica pode retomá-la.
        if let Some(dispatch) = self.dispatcher
            && timeout(Duration::from_secs(16), dispatch.shutdown())
                .await
                .is_err()
        {
            tracing::warn!("prazo de drenagem da outbox excedido");
        }
        if let Some(bus) = self.durable
            && !matches!(
                timeout(Duration::from_secs(5), bus.shutdown()).await,
                Ok(Ok(()))
            )
        {
            tracing::warn!("produtor não encerrou normalmente");
        }
    }
}
