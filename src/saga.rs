//! Sagas orquestradas com diário SQLite local ou SQL distribuído. A identidade de uma execução
//! é a combinação de tenant, nome versionado do fluxo e ID de negócio.
//! Cada efeito externo deve deduplicar a chave de [StepContext].
//! Consulte `docs/saga.md` para tratamento de efeitos incertos e recuperação.
mod store;

use futures_util::FutureExt;
use rand::random;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap, future::Future, panic::AssertUnwindSafe, pin::Pin, sync::Arc,
    time::Duration,
};
pub use store::{SagaSnapshot, SagaStore, SagaSummary};

const MAX_STEPS: usize = 64;
const MAX_JSON: usize = 64 * 1024;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("nome, tenant, ID, limite ou definição da saga inválidos")]
    Configuration,
    #[error("entrada ou resultado da etapa inválido ou maior que 64 KiB")]
    Payload,
    #[error("a chave da saga já tem outra entrada ou sequência de etapas")]
    Conflict,
    #[error("saga inexistente")]
    NotFound,
    #[error("execução reservada ou ainda em espera")]
    Busy,
    #[error("reserva da execução expirou ou foi substituída")]
    LeaseLost,
    #[error("falha de acesso ao diário de sagas")]
    Storage,
    #[error("registro de saga incompatível")]
    Corrupt,
}

/// O handler informa se a operação foi recusada ou se o efeito ainda é incerto.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StepError {
    /// A ação não produziu efeito. Inicie a compensação das etapas anteriores.
    #[error("ação recusada sem efeito")]
    Reject,
    /// O resultado pode ter se perdido. Repita a mesma chave antes de avançar.
    #[error("resultado incerto ou falha transitória")]
    Retry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Running,
    Pending,
    Compensating,
    Failed,
    Completed,
    Compensated,
}

impl Status {
    pub fn terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Compensated)
    }
}

/// Contexto da chamada atual. Em uma compensação, `outputs` inclui também
/// o resultado da própria etapa a desfazer.
pub struct StepContext {
    pub tenant: String,
    pub workflow: String,
    pub id: String,
    pub step: String,
    pub attempt: u32,
    pub idempotency_key: String,
    pub input: Value,
    pub outputs: BTreeMap<String, Value>,
}

/// `Ok` significa que o estado foi gravado. O sucesso de negócio é [Status::Completed].
pub struct Outcome {
    pub status: Status,
    pub rejected_step: Option<String>,
    pub outputs: BTreeMap<String, Value>,
}

type Result<T> = std::result::Result<T, Error>;
type Effect<T> = Arc<
    dyn Fn(StepContext) -> Pin<Box<dyn Future<Output = std::result::Result<T, StepError>> + Send>>
        + Send
        + Sync,
>;

struct Step {
    name: String,
    apply: Effect<Value>,
    undo: Effect<()>,
}

/// Definição em código. Use outro nome ao mudar a semântica de uma etapa.
#[derive(Clone)]
pub struct Saga {
    name: String,
    steps: Vec<Arc<Step>>,
    timeout: Duration,
}

fn valid(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn validate(value: &Value) -> Result<()> {
    // Reserva dois níveis para o envelope do diário, inclusive na retomada.
    let encoded = serde_json::to_vec(&[[value]]).map_err(|_| Error::Payload)?;
    if encoded.len() > MAX_JSON + 4 || serde_json::from_slice::<Value>(&encoded).is_err() {
        return Err(Error::Payload);
    }
    Ok(())
}

impl Saga {
    pub fn new(name: &str) -> Result<Self> {
        if !valid(name) {
            return Err(Error::Configuration);
        }
        Ok(Self {
            name: name.to_owned(),
            steps: vec![],
            timeout: Duration::from_secs(30),
        })
    }

    /// Prazo por chamada, inclusive compensações. De 1 ms a 1 h.
    pub fn timeout(mut self, deadline: Duration) -> Result<Self> {
        if !(Duration::from_millis(1)..=Duration::from_secs(3600)).contains(&deadline) {
            return Err(Error::Configuration);
        }
        self.timeout = deadline;
        Ok(self)
    }

    /// Adiciona uma ação assíncrona e a compensação correspondente.
    /// O resultado da ação fica disponível em `ctx.outputs[nome]` nas próximas etapas.
    pub fn step<F, A, G, B>(mut self, name: &str, apply: F, undo: G) -> Result<Self>
    where
        F: Fn(StepContext) -> A + Send + Sync + 'static,
        A: Future<Output = std::result::Result<Value, StepError>> + Send + 'static,
        G: Fn(StepContext) -> B + Send + Sync + 'static,
        B: Future<Output = std::result::Result<(), StepError>> + Send + 'static,
    {
        if !valid(name)
            || self.steps.len() >= MAX_STEPS
            || self.steps.iter().any(|s| s.name == name)
        {
            return Err(Error::Configuration);
        }
        self.steps.push(Arc::new(Step {
            name: name.to_owned(),
            apply: Arc::new(move |context| Box::pin(apply(context))),
            undo: Arc::new(move |context| Box::pin(undo(context))),
        }));
        Ok(self)
    }
}

#[derive(Clone)]
struct Key {
    tenant: String,
    workflow: String,
    id: String,
}

impl Key {
    fn new(tenant: &str, saga: &Saga, id: &str) -> Result<Self> {
        if !valid(tenant) || !valid(id) || saga.steps.is_empty() {
            return Err(Error::Configuration);
        }
        Ok(Self {
            tenant: tenant.into(),
            workflow: saga.name.clone(),
            id: id.into(),
        })
    }
}

#[derive(Serialize, Deserialize)]
struct State {
    status: Status,
    plan: Vec<String>,
    input: Value,
    outputs: BTreeMap<String, Value>,
    rejected_step: Option<String>,
    attempt: u32,
}

impl State {
    fn outcome(self) -> Outcome {
        Outcome {
            status: self.status,
            rejected_step: self.rejected_step,
            outputs: self.outputs,
        }
    }

    fn next_step(&self) -> Option<usize> {
        match self.status {
            Status::Running if self.outputs.len() < self.plan.len() => Some(self.outputs.len()),
            Status::Compensating => self.outputs.len().checked_sub(1),
            _ => None,
        }
    }

    fn context(&self, key: &Key, step: &str) -> StepContext {
        // O alfabeto de identificadores não permite ':'. Cada direção recebe
        // uma chave própria e todas as repetições preservam essa chave.
        let direction = if self.status == Status::Running {
            "apply"
        } else {
            "undo"
        };
        let raw = format!(
            "arara:saga:v1:{}:{}:{}:{step}:{direction}",
            key.tenant, key.workflow, key.id
        );
        StepContext {
            tenant: key.tenant.clone(),
            id: key.id.clone(),
            workflow: key.workflow.clone(),
            step: step.into(),
            attempt: self.attempt,
            idempotency_key: format!("{:x}", Sha256::digest(raw)),
            input: self.input.clone(),
            outputs: self.outputs.clone(),
        }
    }

    async fn advance(&mut self, key: &Key, step: &Step, deadline: Duration) -> Result<()> {
        let context = self.context(key, &step.name);
        let forward = self.status == Status::Running;
        let call = async {
            if forward {
                (step.apply)(context).await
            } else {
                (step.undo)(context).await.map(|()| Value::Null)
            }
        };
        let result = tokio::time::timeout(deadline, AssertUnwindSafe(call).catch_unwind())
            .await
            .ok()
            .and_then(std::result::Result::ok)
            .unwrap_or(Err(StepError::Retry));
        match result {
            Ok(output) if forward => {
                if let Err(error) = validate(&output) {
                    self.status = Status::Pending;
                    return Err(error);
                }
                self.outputs.insert(step.name.clone(), output);
                if self.outputs.len() == self.plan.len() {
                    self.status = Status::Completed;
                }
            }
            Ok(_) => {
                self.outputs.remove(&step.name);
                if self.outputs.is_empty() {
                    self.status = Status::Compensated;
                }
            }
            Err(_) if !forward => self.status = Status::Failed,
            Err(StepError::Retry) => self.status = Status::Pending,
            Err(StepError::Reject) => {
                self.rejected_step = Some(step.name.clone());
                self.status = if self.outputs.is_empty() {
                    Status::Compensated
                } else {
                    Status::Compensating
                };
            }
        }
        if self.next_step().is_some() {
            self.attempt = 1;
        }
        Ok(())
    }
}

enum Intent {
    Start(Value),
    Resume,
    Recover,
}

/// Contagem das retomadas feitas por [SagaStore::recover].
#[derive(Default, Debug, Serialize)]
pub struct Recovery {
    pub completed: usize,
    pub compensated: usize,
    pub pending: usize,
    pub failed: usize,
    pub busy: usize,
}

impl SagaStore {
    /// Cria e executa uma saga. Repetir a mesma criação devolve o resultado
    /// já registrado, sem reexecutar handlers. Com uma reserva ainda ativa,
    /// devolve [Error::Busy]. Use [Self::resume] para retomar trabalho pendente.
    pub async fn run(&self, saga: &Saga, tenant: &str, id: &str, input: Value) -> Result<Outcome> {
        validate(&input)?;
        self.execute(saga, tenant, id, Intent::Start(input)).await
    }

    /// Retoma a partir da última transição confirmada, inclusive se uma
    /// compensação parou. Uma reserva ativa resulta em [Error::Busy].
    pub async fn resume(&self, saga: &Saga, tenant: &str, id: &str) -> Result<Outcome> {
        self.execute(saga, tenant, id, Intent::Resume).await
    }

    async fn execute(
        &self,
        saga: &Saga,
        tenant: &str,
        id: &str,
        intent: Intent,
    ) -> Result<Outcome> {
        let key = Key::new(tenant, saga, id)?;
        let owner = format!("{:032x}", random::<u128>());
        let lease = saga.timeout.as_secs() + 6;
        let (mut state, claimed) = self.claim(&key, saga, intent, &owner, lease).await?;
        if claimed {
            while let Some(index) = state.next_step() {
                let result = state.advance(&key, &saga.steps[index], saga.timeout).await;
                self.persist(&key, &state, &owner, lease).await?;
                result?;
            }
        }
        Ok(state.outcome())
    }

    /// Retoma até 100 sagas elegíveis deste tenant e fluxo. Falhas de
    /// compensação exigem [Self::resume] explícito.
    pub async fn recover(&self, saga: &Saga, tenant: &str, limit: usize) -> Result<Recovery> {
        if !valid(tenant) || saga.steps.is_empty() || !(1..=100).contains(&limit) {
            return Err(Error::Configuration);
        }
        let mut counts = Recovery::default();
        for id in self.ready(&saga.name, tenant, limit).await? {
            match self.execute(saga, tenant, &id, Intent::Recover).await {
                Ok(outcome) => match outcome.status {
                    Status::Completed => counts.completed += 1,
                    Status::Compensated => counts.compensated += 1,
                    Status::Pending => counts.pending += 1,
                    Status::Failed => counts.failed += 1,
                    _ => return Err(Error::Corrupt),
                },
                Err(Error::Busy) => counts.busy += 1,
                Err(error) => return Err(error),
            }
        }
        Ok(counts)
    }
}
