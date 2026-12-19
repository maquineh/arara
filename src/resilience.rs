//! Limite local de concorrência, prazos e retentativas com atraso exponencial.
//! Cada clone de [Policy] compartilha o mesmo conjunto de permissões.
use rand::Rng;
use serde::Deserialize;
use std::{future::Future, sync::Arc, time::Duration};
use tokio::{
    sync::Semaphore,
    time::{Instant, sleep, timeout_at},
};

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub max_concurrent: usize,
    /// Total de tentativas incluindo a primeira chamada.
    pub attempts: u32,
    pub timeout_ms: u64,
    pub total_ms: u64,
    pub backoff_ms: u64,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            max_concurrent: 64,
            attempts: 1,
            timeout_ms: 3000,
            total_ms: 6000,
            backoff_ms: 50,
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("política de resiliência inválida")]
pub struct InvalidConfig;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Failure<E> {
    #[error("limite de concorrência atingido")]
    Busy,
    #[error("prazo esgotado")]
    Timeout,
    #[error("operação falhou")]
    Failed(E),
}

#[derive(Clone)]
pub struct Policy {
    config: Config,
    permits: Arc<Semaphore>,
}

impl Policy {
    pub fn new(config: Config) -> Result<Self, InvalidConfig> {
        if !(1..=65_535).contains(&config.max_concurrent)
            || !(1..=8).contains(&config.attempts)
            || !(1..=300_000).contains(&config.total_ms)
            || !(1..=config.total_ms).contains(&config.timeout_ms)
            || !(1..=60_000).contains(&config.backoff_ms)
        {
            return Err(InvalidConfig);
        }
        Ok(Self {
            config,
            permits: Arc::new(Semaphore::new(config.max_concurrent)),
        })
    }

    pub fn available(&self) -> usize {
        self.permits.available_permits()
    }

    /// Para efeitos que não podem ser repetidos. Cancelar a espera não reverte o efeito.
    pub async fn once<T, E, F: Future<Output = Result<T, E>>>(
        &self,
        operation: impl FnOnce() -> F,
    ) -> Result<T, Failure<E>> {
        let _permit = self.permits.try_acquire().map_err(|_| Failure::Busy)?;
        let end = Instant::now() + Duration::from_millis(self.config.timeout_ms);
        timeout_at(end, operation())
            .await
            .map_err(|_| Failure::Timeout)?
            .map_err(Failure::Failed)
    }

    /// Use apenas quando repetir for seguro. Repete timeouts e os erros
    /// classificados como transitórios. O orçamento inclui todas as esperas.
    pub async fn retry<T, E, F: Future<Output = Result<T, E>>>(
        &self,
        mut operation: impl FnMut() -> F,
        transient: impl Fn(&E) -> bool,
    ) -> Result<T, Failure<E>> {
        let _permit = self.permits.try_acquire().map_err(|_| Failure::Busy)?;
        let c = self.config;
        let end = Instant::now() + Duration::from_millis(c.total_ms);
        let mut attempt = 1;
        loop {
            let now = Instant::now();
            if now >= end {
                return Err(Failure::Timeout);
            }
            let deadline = end.min(now + Duration::from_millis(c.timeout_ms));
            match timeout_at(deadline, operation()).await {
                Ok(Ok(value)) => return Ok(value),
                Ok(Err(error)) if attempt == c.attempts || !transient(&error) => {
                    return Err(Failure::Failed(error));
                }
                Err(_) if attempt == c.attempts => return Err(Failure::Timeout),
                _ => {}
            }
            let cap = (c.backoff_ms << (attempt - 1)).min(60_000);
            let delay = Duration::from_millis(rand::thread_rng().gen_range((cap / 2).max(1)..=cap));
            if Instant::now() + delay >= end {
                return Err(Failure::Timeout);
            }
            sleep(delay).await;
            attempt += 1;
        }
    }
}
