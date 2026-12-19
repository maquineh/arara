//! Circuit breaker local. Clones compartilham estado e admitem uma única
//! tentativa de recuperação, mesmo com várias requisições simultâneas.

use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::{Instant, timeout};

#[derive(Clone, Copy, Debug)]
pub struct CircuitPolicy {
    threshold: u32,
    open_for: Duration,
    timeout: Duration,
}

#[derive(Debug, thiserror::Error)]
#[error("a política exige limite positivo e prazos de até 24 h, maiores que zero")]
pub struct InvalidPolicy;

impl CircuitPolicy {
    /// Abre após `threshold` erros consecutivos. A próxima tentativa só é
    /// admitida após `open_for`. Cada operação tem o prazo `timeout`.
    pub fn new(
        threshold: u32,
        open_for: Duration,
        timeout: Duration,
    ) -> Result<Self, InvalidPolicy> {
        if threshold == 0
            || [open_for, timeout]
                .iter()
                .any(|d| d.is_zero() || *d > Duration::from_secs(86400))
        {
            return Err(InvalidPolicy);
        }
        Ok(Self {
            threshold,
            open_for,
            timeout,
        })
    }
}

impl Default for CircuitPolicy {
    fn default() -> Self {
        Self {
            threshold: 3,
            open_for: Duration::from_secs(15),
            timeout: Duration::from_secs(3),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Closed,
    Open,
    HalfOpen,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Open => "open",
            Self::HalfOpen => "half_open",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Snapshot {
    pub state: State,
    /// Erros e timeouts acumulados, excluindo recusas e cancelamentos.
    pub failures: u64,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum CallError<E> {
    #[error("circuito aberto ou em recuperação")]
    Open,
    #[error("operação excedeu o prazo")]
    Timeout,
    #[error("falha na operação")]
    Failed(E),
}

#[derive(Default)]
struct Inner {
    generation: u64,
    streak: u32,
    failures: u64,
    reopen_at: Option<Instant>,
    probing: bool,
}

impl Inner {
    fn state(&self) -> State {
        match self.reopen_at {
            None => State::Closed,
            Some(t) if t > Instant::now() => State::Open,
            Some(_) => State::HalfOpen,
        }
    }

    fn open(&mut self, policy: CircuitPolicy) {
        self.generation = self.generation.wrapping_add(1);
        self.reopen_at = Some(Instant::now() + policy.open_for);
        self.probing = false;
        self.streak = 0;
    }
}

#[derive(Clone, Default)]
pub struct CircuitBreaker {
    policy: CircuitPolicy,
    inner: Arc<Mutex<Inner>>,
}

impl CircuitBreaker {
    pub fn new(policy: CircuitPolicy) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let inner = self.inner.lock().unwrap();
        Snapshot {
            state: inner.state(),
            failures: inner.failures,
        }
    }

    /// A função só é chamada quando o circuito permite. Converta respostas
    /// esperadas do servidor (por exemplo, 404) em `Ok` para indicar saúde.
    pub async fn call<T, E, F: Future<Output = Result<T, E>>>(
        &self,
        operation: impl FnOnce() -> F,
    ) -> Result<T, CallError<E>> {
        let permit = {
            let mut inner = self.inner.lock().unwrap();
            match inner.state() {
                State::Closed => {}
                State::HalfOpen if !inner.probing => inner.probing = true,
                _ => return Err(CallError::Open),
            }
            Permit {
                circuit: self,
                generation: inner.generation,
                completed: false,
            }
        };
        let result = match timeout(self.policy.timeout, operation()).await {
            Ok(value) => value.map_err(CallError::Failed),
            Err(_) => Err(CallError::Timeout),
        };
        permit.finish(result.is_ok());
        result
    }
}

// Nenhuma trava atravessa um await. Uma resposta atrasada de uma geração
// anterior não pode desfazer a decisão tomada pelo circuito atual.
struct Permit<'a> {
    circuit: &'a CircuitBreaker,
    generation: u64,
    completed: bool,
}

impl Permit<'_> {
    fn finish(mut self, success: bool) {
        self.completed = true;
        let mut inner = self.circuit.inner.lock().unwrap();
        if !success {
            inner.failures = inner.failures.saturating_add(1);
        }
        if inner.generation != self.generation {
            return;
        }
        if success {
            inner.streak = 0;
            inner.reopen_at = None;
            inner.probing = false;
        } else {
            inner.streak += 1;
            if inner.probing || inner.streak >= self.circuit.policy.threshold {
                inner.open(self.circuit.policy);
            }
        }
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        if !self.completed {
            let mut inner = self.circuit.inner.lock().unwrap();
            if self.generation == inner.generation && inner.probing {
                // Uma sonda cancelada não deve bloquear o circuito para sempre.
                inner.open(self.circuit.policy);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};
    use tokio::sync::oneshot;

    fn breaker() -> CircuitBreaker {
        CircuitBreaker::new(
            CircuitPolicy::new(1, Duration::from_secs(1), Duration::from_millis(30)).unwrap(),
        )
    }

    #[tokio::test]
    async fn policy_and_streak() {
        let second = Duration::from_secs(1);
        assert!(CircuitPolicy::new(0, second, second).is_err());
        assert!(CircuitPolicy::new(1, second, Duration::ZERO).is_err());
        assert!(CircuitPolicy::new(1, Duration::MAX, second).is_err());
        let b = CircuitBreaker::default();
        for _ in 0..2 {
            assert_eq!(
                b.call(|| ready(Err::<(), _>(7))).await,
                Err(CallError::Failed(7))
            );
        }
        b.call(|| ready(Ok::<_, ()>(()))).await.unwrap();
        let _ = b.call(|| ready(Err::<(), _>(7))).await;
        assert_eq!(b.snapshot().state, State::Closed);
        assert_eq!(b.snapshot().failures, 3);
    }

    #[tokio::test]
    async fn timeout_probe_cancellation_and_recovery() {
        let b = breaker();
        assert_eq!(
            b.call(pending::<Result<(), ()>>).await,
            Err(CallError::Timeout)
        );
        assert_eq!(b.snapshot().state, State::Open);
        b.inner.lock().unwrap().reopen_at = Some(Instant::now());
        assert_eq!(b.snapshot().state, State::HalfOpen);
        let (tx, rx) = oneshot::channel();
        let probe = b.clone();
        let task = tokio::spawn(async move {
            probe
                .call(|| async {
                    tx.send(()).unwrap();
                    pending::<Result<(), ()>>().await
                })
                .await
        });
        rx.await.unwrap();
        assert_eq!(
            b.call(|| ready(Ok::<_, ()>(()))).await,
            Err(CallError::Open)
        );
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(b.snapshot().state, State::Open);
        assert_eq!(b.snapshot().failures, 1);
        b.inner.lock().unwrap().reopen_at = Some(Instant::now());
        b.call(|| ready(Ok::<_, ()>(()))).await.unwrap();
        assert_eq!(b.snapshot().state, State::Closed);
    }

    #[tokio::test]
    async fn late_success_cannot_close_new_circuit() {
        let b = breaker();
        let other = b.clone();
        b.call(|| async move {
            let _ = other.call(|| ready(Err::<(), _>(()))).await;
            Ok::<_, ()>(())
        })
        .await
        .unwrap();
        assert_eq!(b.snapshot().state, State::Open);
        assert_eq!(b.snapshot().failures, 1);
    }
}
