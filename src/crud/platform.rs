//! Integrações optativas do comando serve. DDL só nos comandos plan/migrate.
use super::{Database, Keycloak, Result, Tenant};
use crate::{
    App,
    admin::Admin,
    discovery::Discovery,
    durable::DurableBus,
    gateway::Gateway,
    grpc::{Grpc, Running},
    outbox::{Dispatcher, Outbox},
    saga::SagaStore,
};
use std::time::Duration;
use tokio::time::timeout;

pub(super) struct Platform {
    gateway: Option<Gateway>,
    grpc: Option<Running>,
    durable: Option<DurableBus>,
    dispatcher: Option<Dispatcher>,
    sagas: Option<SagaStore>,
}

pub(super) fn outboxes(db: &Database, targets: &[Tenant]) -> Result<Vec<Outbox>> {
    if !super::flag("ARARA_OUTBOX")? {
        return Ok(vec![]);
    }
    targets
        .iter()
        .map(|tenant| Ok(Outbox::new(db.clone(), tenant.id(), tenant.schema())?))
        .collect()
}

impl Platform {
    pub(super) async fn start(
        title: &str,
        auth: Option<Keycloak>,
        discovery: Option<Discovery>,
        boxes: Vec<Outbox>,
    ) -> Result<Self> {
        let gateway = Gateway::from_env(auth, discovery)?;
        let grpc = Grpc::from_env(title)?;
        let durable = DurableBus::from_env_for(title).await?;
        if !boxes.is_empty() && durable.is_none() {
            return Err("ARARA_OUTBOX=1 exige ARARA_DURABLE_BACKEND em serve".into());
        }
        let sagas = SagaStore::from_env().await?;
        let grpc = match grpc {
            Some(server) => Some(server.start().await?),
            None => None,
        };
        let dispatcher = match &durable {
            Some(bus) if !boxes.is_empty() => Some(Dispatcher::spawn(boxes, bus.clone())?),
            _ => None,
        };
        Ok(Self {
            gateway,
            grpc,
            durable,
            dispatcher,
            sagas,
        })
    }

    pub(super) fn install(&self, mut app: App, mut panel: Option<Admin>) -> (App, Option<Admin>) {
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
