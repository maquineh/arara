//! Pools opcionais para as consultas da aplicação. Os drivers preservam os
//! parâmetros e os tipos nativos de cada banco. Veja `docs/bancos.md`.

#[cfg(any(feature = "postgres", feature = "oracle"))]
use std::env;
use std::time::Duration;
use thiserror::Error;

#[cfg(feature = "oracle")]
mod ora;
#[cfg(feature = "oracle")]
pub use ora::{Oracle, OracleSession};

#[cfg(feature = "postgres")]
mod pg;
#[cfg(feature = "postgres")]
pub use pg::{PgRow, PgTransaction, Postgres};

pub type DbResult<T> = Result<T, DbError>;

/// As mensagens dos drivers podem incluir SQL e valores de negócio.
/// A fronteira pública conserva os códigos de diagnóstico, sem o texto bruto.
#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum DbError {
    #[error("configuração inválida ou ausente em {0}")]
    Config(&'static str),
    #[error("tempo esgotado ao obter uma conexão")]
    PoolTimeout,
    #[error("pool indisponível")]
    PoolUnavailable,
    #[error("falha na tarefa de banco")]
    Worker,
    #[error("quantidade de linhas inesperada")]
    Cardinality,
    #[error("transação interrompida pela aplicação")]
    Aborted,
    #[error("falha no rollback ({rollback}) após erro na operação ({operation})")]
    Rollback {
        operation: Box<DbError>,
        rollback: Box<DbError>,
    },
    #[cfg(feature = "postgres")]
    #[error("falha PostgreSQL (SQLSTATE {sqlstate:?})")]
    Postgres { sqlstate: Option<String> },
    #[cfg(feature = "oracle")]
    #[error("falha Oracle (OCI {oci:?}, DPI {dpi:?})")]
    Oracle { oci: Option<i32>, dpi: Option<i32> },
}

#[cfg(any(feature = "postgres", feature = "oracle", test))]
impl DbError {
    fn after_rollback(self, result: DbResult<()>) -> Self {
        match result {
            Ok(()) => self,
            Err(rollback) => Self::Rollback {
                operation: Box::new(self),
                rollback: Box::new(rollback),
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PoolOptions {
    /// Máximo de conexões por instância deste pool.
    pub max_connections: u32,
    /// Limite da fila para obter uma conexão.
    pub wait_timeout: Duration,
    /// Por comando no PostgreSQL e por ida e volta de rede no Oracle.
    pub query_timeout: Duration,
}

impl Default for PoolOptions {
    fn default() -> Self {
        Self {
            max_connections: 8,
            wait_timeout: Duration::from_secs(5),
            query_timeout: Duration::from_secs(15),
        }
    }
}

#[cfg(any(feature = "postgres", feature = "oracle", test))]
impl PoolOptions {
    fn validate(self) -> DbResult<Self> {
        if self.max_connections == 0
            || self.max_connections as usize > tokio::sync::Semaphore::MAX_PERMITS
        {
            return Err(DbError::Config("max_connections"));
        }
        for (name, value) in [
            ("wait_timeout", self.wait_timeout),
            ("query_timeout", self.query_timeout),
        ] {
            if !(1..=i32::MAX as u128).contains(&value.as_millis()) {
                return Err(DbError::Config(name));
            }
        }
        Ok(self)
    }

    #[cfg(any(feature = "postgres", feature = "oracle"))]
    fn from_env(prefix: &'static str) -> DbResult<Self> {
        fn number(name: String, default: u32, key: &'static str) -> DbResult<u32> {
            match env::var(name) {
                Ok(text) => text.parse().map_err(|_| DbError::Config(key)),
                Err(env::VarError::NotPresent) => Ok(default),
                Err(_) => Err(DbError::Config(key)),
            }
        }
        let defaults = Self::default();
        let timeout = |key: &str, duration: Duration| -> DbResult<Duration> {
            Ok(Duration::from_millis(
                number(
                    format!("{prefix}_{key}"),
                    duration.as_millis() as u32,
                    prefix,
                )?
                .into(),
            ))
        };
        Self {
            max_connections: number(
                format!("{prefix}_MAX_CONNECTIONS"),
                defaults.max_connections,
                prefix,
            )?,
            wait_timeout: timeout("WAIT_MS", defaults.wait_timeout)?,
            query_timeout: timeout("QUERY_MS", defaults.query_timeout)?,
        }
        .validate()
    }
}

#[cfg(any(feature = "postgres", feature = "oracle"))]
fn required_env(key: &'static str) -> DbResult<String> {
    env::var(key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or(DbError::Config(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_reject_zero_submillisecond_and_overflow() {
        for timeout in [Duration::ZERO, Duration::from_nanos(1), Duration::MAX] {
            assert!(
                PoolOptions {
                    wait_timeout: timeout,
                    ..Default::default()
                }
                .validate()
                .is_err()
            );
            assert!(
                PoolOptions {
                    query_timeout: timeout,
                    ..Default::default()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            PoolOptions {
                max_connections: 0,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(PoolOptions::default().validate().is_ok());
    }

    #[test]
    fn rollback_keeps_both_failures() {
        let error = DbError::Aborted.after_rollback(Err(DbError::PoolUnavailable));
        assert!(matches!(error, DbError::Rollback { operation, rollback }
            if *operation == DbError::Aborted && *rollback == DbError::PoolUnavailable));
    }
}
