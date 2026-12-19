//! Ciclo de vida das integrações no comando serve.
use super::{
    Application, Database, EventBus, EventHub, Keycloak, Options, RateLimiter, RedisCache, Result,
    Scheduler, Tenants,
};
use crate::{admin::Admin, discovery::Discovery, observability::Observability};
use std::{env, future::IntoFuture, net::SocketAddr, time::Duration};
use tokio::time::timeout;

fn scheduler(name: &str) -> Result<Scheduler> {
    match env::var("ARARA_CRON_REDIS_URL") {
        Ok(url) => {
            let prefix = env::var_os("ARARA_CRON_PREFIX").unwrap_or_else(|| name.into());
            Ok(Scheduler::with_redis(
                &url,
                prefix.to_str().ok_or("ARARA_CRON_PREFIX inválido")?,
            )?)
        }
        Err(env::VarError::NotPresent) => Ok(Scheduler::new()),
        Err(e) => Err(e.into()),
    }
}

async fn stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! { _ = term.recv() => (), _ = tokio::signal::ctrl_c() => () }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

impl Application {
    pub(super) async fn serve(
        mut self,
        db: Database,
        auth: Option<Keycloak>,
        tenants: Tenants,
        bind: SocketAddr,
    ) -> Result<()> {
        let admin = match env::var("ARARA_ADMIN").as_deref() {
            Err(env::VarError::NotPresent) | Ok("0") => None,
            Ok("1") => Some(
                auth.clone()
                    .ok_or("ARARA_ADMIN=1 exige autenticação Keycloak")?,
            ),
            _ => return Err("ARARA_ADMIN deve ser 0 ou 1".into()),
        };
        let cache = RedisCache::from_env().await?;
        let options = Options {
            tenants,
            limiter: RateLimiter::from_env()?,
            hub: EventHub::from_env()?,
        };
        let obs = Observability::from_env(&self.title)?;
        let discovery = Discovery::from_env()?;
        let bus = EventBus::from_env_for(options.hub.clone(), &self.title).await?;
        let jobs = scheduler(&self.title)?;
        let listener = tokio::net::TcpListener::bind(bind).await?;
        let address = listener.local_addr()?;
        for configure in self.tasks.drain(..) {
            configure(&jobs)?;
        }
        let mut app = self.base.service(jobs.clone()).service(obs.clone());
        if let Some(d) = discovery.as_ref() {
            app = app.service(d.clone());
        }
        if let Some(b) = bus.as_ref() {
            app = app.service(b.clone());
        }
        if let Some(auth) = admin {
            let mut panel = Admin::keycloak(&self.title, auth, obs.clone()).scheduler(jobs.clone());
            if let Some(d) = discovery.as_ref() {
                panel = panel.discovery(d.clone());
            }
            if let Some(b) = bus.as_ref() {
                panel = panel.event_bus(b.clone());
            }
            app = app.merge(panel.router());
        }
        self.base = obs.instrument(app);
        let router = self
            .assemble(db, auth, cache, options, bus.clone())
            .into_router();
        let registration = match discovery {
            Some(d) => d.start_registration_from_env().await?,
            None => None,
        };
        println!("Swagger UI em http://{address}/docs");
        // Uma conexão SSE não deve impedir o encerramento do processo.
        let (tx, rx) = tokio::sync::oneshot::channel();
        let server = axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .into_future();
        tokio::pin!(server);
        let result = tokio::select! {
            result = &mut server => result,
            _ = stop() => {
                let _ = tx.send(());
                timeout(Duration::from_secs(3), &mut server).await.unwrap_or(Ok(()))
            }
        };
        if let Some(reg) = registration
            && reg.shutdown().await.is_err()
        {
            tracing::warn!("registro indisponível durante a saída, aguardando expiração do lease");
        }
        if timeout(Duration::from_secs(3), jobs.shutdown())
            .await
            .is_err()
        {
            tracing::warn!("prazo de encerramento das tarefas excedido");
        }
        if let Some(bus) = bus {
            bus.shutdown().await;
        }
        obs.shutdown().await?;
        Ok(result?)
    }
}
