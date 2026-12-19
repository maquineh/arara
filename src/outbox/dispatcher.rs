use super::{Dispatch, DurableBus, Error, Outbox, Result, Stats};
use futures_util::{StreamExt, stream};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{runtime::Handle, sync::watch, time::sleep};

/// Um publicador compartilhado pelos controllers e pelo Admin. O loop
/// termina ao descartar o último clone ou chamar [Dispatcher::shutdown].
#[derive(Clone)]
pub struct Dispatcher {
    queues: Arc<BTreeMap<Arc<str>, Outbox>>,
    stop: watch::Sender<()>,
}

impl Dispatcher {
    /// Cada rodada tenta despachar um evento de cada tenant com até quatro
    /// reservas simultâneas. Use um único destino por tabela de outbox.
    pub fn spawn(boxes: Vec<Outbox>, bus: DurableBus) -> Result<Self> {
        if boxes.is_empty() {
            return Err(Error::Invalid("nenhuma outbox configurada"));
        }
        let mut map = BTreeMap::new();
        for queue in boxes {
            if map.insert(queue.tenant.clone(), queue).is_some() {
                return Err(Error::Invalid("tenant repetido na outbox"));
            }
        }
        let queues = Arc::new(map);
        let worker = queues.clone();
        let (stop, mut signal) = watch::channel(());
        Handle::try_current()
            .map_err(|_| Error::Invalid("dispatcher exige Tokio"))?
            .spawn(async move {
                tokio::select! {
                    biased;
                    _ = signal.changed() => (),
                    _ = dispatch(worker, bus) => (),
                }
            });
        Ok(Self { queues, stop })
    }

    /// O encerramento cancela o loop. Uma reserva pendente fica disponível
    /// para uma nova tentativa após a expiração, com o ID original.
    pub async fn shutdown(&self) {
        self.stop.send_replace(());
        self.stop.closed().await;
    }

    #[cfg(feature = "crud")]
    pub(crate) fn for_tenant(&self, tenant: &crate::tenant::Tenant) -> Result<Outbox> {
        self.queues
            .get(tenant.id())
            .filter(|q| q.schema_name() == tenant.schema())
            .cloned()
            .ok_or(Error::Invalid("tenant sem outbox correspondente"))
    }

    pub async fn snapshot(&self) -> Result<Stats> {
        let mut total = Stats::default();
        for queue in self.queues.values() {
            let stats = queue.snapshot().await?;
            total.pending += stats.pending;
            total.retrying += stats.retrying;
            total.delivering += stats.delivering;
            total.published += stats.published;
            total.dead += stats.dead;
        }
        Ok(total)
    }

    /// Reativa os eventos em falha terminal. Cada tenant usa uma transação
    /// própria. Em caso de falha parcial, a operação pode ser repetida.
    pub async fn retry_dead(&self) -> Result<u64> {
        let mut count = 0;
        for queue in self.queues.values() {
            count += queue.retry_dead().await?;
        }
        Ok(count)
    }
}

async fn dispatch(queues: Arc<BTreeMap<Arc<str>, Outbox>>, bus: DurableBus) {
    loop {
        let mut progress = false;
        let jobs = stream::iter(queues.values().cloned().collect::<Vec<_>>())
            .map(|queue| {
                let bus = bus.clone();
                async move { queue.dispatch_once(&bus).await }
            })
            .buffer_unordered(4);
        tokio::pin!(jobs);
        while let Some(result) = jobs.next().await {
            match result {
                Ok(Dispatch::Idle) => (),
                Ok(Dispatch::Dead) => tracing::error!("evento da outbox em falha terminal"),
                Ok(_) => progress = true,
                Err(_) => tracing::warn!("falha na operação da outbox"),
            }
        }
        if !progress {
            sleep(Duration::from_millis(500)).await;
        }
    }
}
