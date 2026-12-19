//! Agendamento assíncrono em UTC, com um executor por tarefa.
//!
//! Registre tarefas em um runtime Tokio com temporizadores. Os clones do
//! [`Scheduler`] compartilham a agenda. Consulte também `examples/cron.rs`.

use std::{
    collections::BTreeMap,
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex},
    time::Duration,
};

use chrono::{DateTime, SecondsFormat, Timelike, Utc};
use croner::Cron;
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared, join_all},
};
use serde::Serialize;
use tokio::{runtime::Handle, sync::Notify, task::JoinHandle, time::sleep};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("use de 1 a 128 caracteres ASCII entre letras, dígitos, ponto, hífen e sublinhado")]
    InvalidName,
    #[error("expressão cron inválida ou sem próxima ocorrência em UTC")]
    InvalidSchedule,
    #[error("registre as tarefas dentro do runtime Tokio")]
    NoRuntime,
    #[error("tarefa já registrada")]
    Duplicate,
    #[error("tarefa inexistente")]
    NotFound,
    #[error("tarefa em execução")]
    Busy,
    #[error("tarefa pausada")]
    Paused,
    #[error("agendador encerrado")]
    Closed,
    #[cfg(feature = "redis")]
    #[error("configuração inválida de Redis")]
    Redis,
}

/// O agendador conta a falha sem armazenar mensagens ou dados de negócio.
#[derive(Debug, thiserror::Error)]
#[error("falha na execução da tarefa")]
pub struct JobError;

#[derive(Debug, Clone, Serialize)]
pub struct JobStatus {
    pub name: String,
    pub schedule: String,
    pub paused: bool,
    pub running: bool,
    pub runs: u64,
    pub failures: u64,
    /// Instante RFC 3339 em UTC. Ausente durante pausa ou execução.
    pub next_run: Option<String>,
}

#[derive(Clone, Default)]
pub struct Scheduler {
    registry: Arc<Mutex<Registry>>,
    #[cfg(feature = "redis")]
    coordinator: Option<Coordinator>,
}

#[derive(Default)]
struct Registry {
    jobs: BTreeMap<String, Entry>,
    closing: Option<Shared<BoxFuture<'static, ()>>>,
}

struct Entry {
    job: Arc<Job>,
    worker: JoinHandle<()>,
}

impl Drop for Registry {
    fn drop(&mut self) {
        for entry in self.jobs.values() {
            entry.worker.abort();
        }
    }
}

struct Job {
    name: String,
    expression: String,
    cron: Cron,
    state: Mutex<State>,
    wake: Notify,
    #[cfg(feature = "redis")]
    coordinator: Option<Coordinator>,
}

#[derive(Default)]
struct State {
    paused: bool,
    running: bool,
    manual: bool,
    runs: u64,
    failures: u64,
    next: Option<DateTime<Utc>>,
}

fn valid_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn parse(expression: &str) -> Result<Cron, Error> {
    if expression.len() > 512
        || !expression.is_ascii()
        || !(5..=6).contains(&expression.split_whitespace().count())
        || expression
            .split_whitespace()
            .any(|field| field.split(',').any(str::is_empty))
    {
        return Err(Error::InvalidSchedule);
    }
    expression.parse().map_err(|_| Error::InvalidSchedule)
}

fn next(cron: &Cron, after: DateTime<Utc>) -> Result<DateTime<Utc>, Error> {
    // O croner pode preservar os nanossegundos da entrada. Todas as
    // réplicas precisam calcular exatamente o mesmo segundo de disparo.
    cron.find_next_occurrence(&after.with_nanosecond(0).unwrap(), false)
        .map_err(|_| Error::InvalidSchedule)
}

impl Scheduler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reserva cada ocorrência automática em Redis antes da execução.
    /// Use o mesmo namespace e relógios sincronizados em todas as réplicas.
    #[cfg(feature = "redis")]
    pub fn with_redis(url: &str, namespace: &str) -> Result<Self, Error> {
        if !valid_name(namespace) || namespace.len() > 64 {
            return Err(Error::Redis);
        }
        let cache = crate::cache::RedisCache::new(url, namespace, 300).map_err(|_| Error::Redis)?;
        Ok(Self {
            coordinator: Some(Coordinator {
                cache,
                namespace: namespace.into(),
            }),
            ..Self::default()
        })
    }

    /// Inicia a agenda. Use cinco campos ou acrescente os segundos à esquerda.
    pub fn add<F, Fut>(&self, name: &str, expression: &str, handler: F) -> Result<(), Error>
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), JobError>> + Send + 'static,
    {
        if !valid_name(name) {
            return Err(Error::InvalidName);
        }
        let cron = parse(expression)?;
        let first = next(&cron, Utc::now())?;
        let runtime = Handle::try_current().map_err(|_| Error::NoRuntime)?;
        let mut registry = self.registry.lock().unwrap();
        if registry.closing.is_some() {
            return Err(Error::Closed);
        }
        if registry.jobs.contains_key(name) {
            return Err(Error::Duplicate);
        }
        let job = Arc::new(Job {
            name: name.into(),
            expression: expression.into(),
            cron,
            state: Mutex::new(State {
                next: Some(first),
                ..State::default()
            }),
            wake: Notify::new(),
            #[cfg(feature = "redis")]
            coordinator: self.coordinator.clone(),
        });
        let worker = runtime.spawn(job.clone().work(handler));
        registry.jobs.insert(name.into(), Entry { job, worker });
        Ok(())
    }

    fn update(
        &self,
        name: &str,
        change: impl FnOnce(&Job, &mut State) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let registry = self.registry.lock().unwrap();
        if registry.closing.is_some() {
            return Err(Error::Closed);
        }
        let job = &registry.jobs.get(name).ok_or(Error::NotFound)?.job;
        change(job, &mut job.state.lock().unwrap())?;
        job.wake.notify_one();
        Ok(())
    }

    /// Suspende os próximos disparos. Uma tarefa já aceita pode terminar.
    pub fn pause(&self, name: &str) -> Result<(), Error> {
        self.update(name, |_, state| {
            state.paused = true;
            state.next = None;
            Ok(())
        })
    }

    /// Volta a agendar a partir de agora, sem repor ocorrências perdidas.
    pub fn resume(&self, name: &str) -> Result<(), Error> {
        self.update(name, |job, state| {
            if state.paused && !state.running {
                state.next = Some(next(&job.cron, Utc::now())?);
            }
            state.paused = false;
            Ok(())
        })
    }

    /// Reserva uma execução manual local. Retorna assim que a tarefa for aceita.
    pub fn run_now(&self, name: &str) -> Result<(), Error> {
        self.update(name, |_, state| {
            if state.paused {
                return Err(Error::Paused);
            }
            if state.running {
                return Err(Error::Busy);
            }
            state.running = true;
            state.manual = true;
            state.next = None;
            Ok(())
        })
    }

    /// Remove uma tarefa ociosa. Para drenar uma tarefa ocupada, pause-a primeiro.
    pub fn remove(&self, name: &str) -> Result<(), Error> {
        let mut registry = self.registry.lock().unwrap();
        if registry.closing.is_some() {
            return Err(Error::Closed);
        }
        let entry = registry.jobs.get(name).ok_or(Error::NotFound)?;
        {
            let mut state = entry.job.state.lock().unwrap();
            if state.running {
                return Err(Error::Busy);
            }
            // Impede o início de uma ocorrência entre a checagem e o abort.
            state.paused = true;
            state.next = None;
        }
        entry.worker.abort();
        registry.jobs.remove(name);
        Ok(())
    }

    /// Estado local em ordem de nome.
    pub fn snapshot(&self) -> Vec<JobStatus> {
        self.registry
            .lock()
            .unwrap()
            .jobs
            .values()
            .map(|entry| {
                let job = &entry.job;
                let state = job.state.lock().unwrap();
                JobStatus {
                    name: job.name.clone(),
                    schedule: job.expression.clone(),
                    paused: state.paused,
                    running: state.running,
                    runs: state.runs,
                    failures: state.failures,
                    next_run: state
                        .next
                        .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true)),
                }
            })
            .collect()
    }

    /// Cancela inclusive os handlers em andamento e aguarda a saída dos executores.
    /// Todos os clones observam o mesmo encerramento.
    pub async fn shutdown(&self) {
        let closing = {
            let mut registry = self.registry.lock().unwrap();
            if let Some(closing) = &registry.closing {
                closing.clone()
            } else {
                let workers = std::mem::take(&mut registry.jobs)
                    .into_values()
                    .map(|entry| {
                        entry.worker.abort();
                        entry.worker
                    });
                let closing = join_all(workers).map(drop).boxed().shared();
                registry.closing = Some(closing.clone());
                closing
            }
        };
        closing.await;
    }
}

enum Action {
    Wait(Option<Duration>),
    Run(Option<DateTime<Utc>>),
}

impl Job {
    fn action(&self) -> Action {
        let mut state = self.state.lock().unwrap();
        if std::mem::take(&mut state.manual) {
            return Action::Run(None);
        }
        let Some(due) = state.next else {
            return Action::Wait(None);
        };
        let now = Utc::now();
        if due > now {
            // Releia o relógio de parede depois de ajustes do relógio do sistema.
            return Action::Wait(Some(
                (due - now).to_std().unwrap().min(Duration::from_secs(30)),
            ));
        }
        state.running = true;
        state.next = None;
        Action::Run(Some(due))
    }

    async fn work<F, Fut>(self: Arc<Self>, handler: F)
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<(), JobError>>,
    {
        loop {
            let scheduled = match self.action() {
                Action::Wait(None) => {
                    self.wake.notified().await;
                    continue;
                }
                Action::Wait(Some(delay)) => {
                    tokio::select! {
                        _ = sleep(delay) => (),
                        _ = self.wake.notified() => (),
                    }
                    continue;
                }
                Action::Run(due) => due,
            };
            #[cfg(feature = "redis")]
            let claim = match (&self.coordinator, scheduled) {
                (Some(coordinator), Some(due)) => coordinator.claim(&self.name, due).await,
                _ => Ok(true),
            };
            #[cfg(not(feature = "redis"))]
            let claim: Result<bool, JobError> = Ok(true);

            let failed = match claim {
                Ok(true) => {
                    let result = AssertUnwindSafe(async { handler().await })
                        .catch_unwind()
                        .await;
                    !matches!(result, Ok(Ok(())))
                }
                Ok(false) => false, // Outra réplica já reservou o horário.
                Err(_) => true,
            };
            if failed {
                tracing::warn!(job = %self.name, "falha na execução ou reserva da tarefa cron");
            }
            let mut state = self.state.lock().unwrap();
            state.running = false;
            if !matches!(claim, Ok(false)) {
                state.runs = state.runs.saturating_add(1);
                state.failures = state.failures.saturating_add(u64::from(failed));
            }
            if !state.paused {
                let now = Utc::now();
                state.next = next(&self.cron, scheduled.unwrap_or(now).max(now)).ok();
                state.paused = state.next.is_none();
            }
        }
    }
}

#[cfg(feature = "redis")]
#[derive(Clone)]
struct Coordinator {
    cache: crate::cache::RedisCache,
    namespace: String,
}

#[cfg(feature = "redis")]
impl Coordinator {
    async fn claim(&self, name: &str, due: DateTime<Utc>) -> Result<bool, JobError> {
        let key = format!("{}:cron:v1:{name}:{}", self.namespace, due.timestamp());
        tokio::time::timeout(Duration::from_millis(500), async {
            let mut conn = self.cache.connection().await.map_err(|_| JobError)?;
            let acquired = redis::cmd("SET")
                .arg(key)
                .arg(1)
                .arg("NX")
                .arg("EX")
                .arg(300)
                .query_async::<Option<String>>(&mut conn)
                .await
                .map_err(|_| JobError)?;
            Ok(acquired.is_some())
        })
        .await
        .map_err(|_| JobError)?
    }
}

#[cfg(test)]
mod tests;
