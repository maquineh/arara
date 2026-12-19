use crate::{Dialect, Error, Model, Outcome, Query, Result, Statement};
use arara_db::DbError;
use async_trait::async_trait;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

/// API de baixo nível para uma base ou transação. Um executor falso também pode
/// capturar o SQL renderizado sem carregar uma biblioteca de banco nativa.
#[async_trait]
pub trait Executor: Send + Sync {
    fn dialect(&self) -> Dialect;
    fn in_transaction(&self) -> bool {
        false
    }
    /// Reserva uma sessão para lotes e callbacks. Executores externos podem
    /// representar uma transação ativa implementando `in_transaction`.
    #[doc(hidden)]
    async fn begin_unit(&self) -> Result<Transaction> {
        Err(Error::Invalid(
            "esta operação exige um executor transacional",
        ))
    }
    /// Invalida uma transação quando uma operação composta falha ou é cancelada.
    #[doc(hidden)]
    fn mark_failed(&self) {}
    async fn run(&self, stmt: Statement) -> Result<Outcome>;
}

#[async_trait]
trait Driver: Executor {
    async fn open(&self) -> Result<Transaction>;
}

/// Clones compartilham o mesmo pool. Nenhum servidor web é necessário.
#[derive(Clone)]
pub struct Database(Arc<dyn Driver>);
impl Database {
    #[cfg(feature = "postgres")]
    pub fn from_postgres(pool: arara_db::Postgres) -> Self {
        Self(Arc::new(pool))
    }
    #[cfg(feature = "oracle")]
    pub fn from_oracle(pool: arara_db::Oracle) -> Self {
        Self(Arc::new(pool))
    }

    pub fn model<M: Model>(&self) -> Query<'_, M> {
        Query::new(self)
    }
    pub async fn begin(&self) -> Result<Transaction> {
        self.0.open().await
    }

    /// Executa a closure em uma conexão reservada. O sucesso confirma a unidade
    /// de trabalho. Erro ou cancelamento solicita rollback.
    pub async fn transaction<T>(
        &self,
        work: impl AsyncFnOnce(&Transaction) -> Result<T>,
    ) -> Result<T> {
        let tx = self.begin().await?;
        match work(&tx).await {
            Ok(result) => {
                tx.commit().await?;
                Ok(result)
            }
            Err(operation) => match tx.rollback().await {
                Ok(()) => Err(operation),
                Err(rollback) => Err(Error::Rollback {
                    operation: Box::new(operation),
                    rollback: Box::new(rollback),
                }),
            },
        }
    }
}
#[async_trait]
impl Executor for Database {
    async fn begin_unit(&self) -> Result<Transaction> {
        self.begin().await
    }
    fn dialect(&self) -> Dialect {
        self.0.dialect()
    }
    async fn run(&self, stmt: Statement) -> Result<Outcome> {
        self.0.run(stmt).await
    }
}

// No perfil sem driver, a API de SQL e os executores de teste continuam disponíveis.
#[cfg_attr(not(any(feature = "postgres", feature = "oracle")), allow(dead_code))]
enum Command {
    Run(Statement, oneshot::Sender<Result<Outcome>>),
    Commit,
    Rollback,
}

/// Mantém uma conexão exclusiva no driver. Sem Commit explícito, fechar o
/// canal (inclusive ao descartar o handle) cancela a transação no worker.
#[must_use = "use commit ou rollback ao concluir a transação"]
pub struct Transaction {
    dialect: Dialect,
    send: mpsc::Sender<Command>,
    failed: AtomicBool,
    done: JoinHandle<arara_db::DbResult<()>>,
}

impl Transaction {
    pub fn model<M: Model>(&self) -> Query<'_, M> {
        Query::new(self)
    }
    pub async fn commit(self) -> Result<()> {
        self.finish(true).await
    }
    pub async fn rollback(self) -> Result<()> {
        self.finish(false).await
    }

    async fn finish(self, commit: bool) -> Result<()> {
        let end = if commit && !self.failed.load(Ordering::Acquire) {
            Command::Commit
        } else {
            Command::Rollback
        };
        let _ = self.send.send(end).await;
        let result = self.done.await.map_err(|_| DbError::Worker)?;
        match result {
            Err(DbError::Aborted) if !commit => Ok(()),
            Err(DbError::Aborted) => Err(Error::RollbackOnly),
            other => other.map_err(Into::into),
        }
    }
}

#[async_trait]
impl Executor for Transaction {
    fn mark_failed(&self) {
        self.failed.store(true, Ordering::Release);
    }
    fn dialect(&self) -> Dialect {
        self.dialect
    }
    fn in_transaction(&self) -> bool {
        true
    }
    async fn run(&self, stmt: Statement) -> Result<Outcome> {
        if self.failed.load(Ordering::Acquire) {
            return Err(Error::RollbackOnly);
        }
        let (send, recv) = oneshot::channel();
        self.send
            .send(Command::Run(stmt, send))
            .await
            .map_err(|_| Error::RollbackOnly)?;
        recv.await.map_err(|_| Error::RollbackOnly)?
    }
}

#[cfg(any(feature = "postgres", feature = "oracle"))]
async fn start(
    dialect: Dialect,
    send: mpsc::Sender<Command>,
    ready: oneshot::Receiver<()>,
    done: JoinHandle<arara_db::DbResult<()>>,
) -> Result<Transaction> {
    if ready.await.is_err() {
        done.await.map_err(|_| DbError::Worker)??;
        return Err(Error::RollbackOnly);
    }
    Ok(Transaction {
        failed: AtomicBool::new(false),
        dialect,
        send,
        done,
    })
}

#[cfg(any(feature = "postgres", feature = "oracle"))]
fn answer(
    reply: oneshot::Sender<Result<Outcome>>,
    result: Result<Outcome>,
) -> arara_db::DbResult<()> {
    let failed = result.is_err();
    // Se o chamador abandonou uma escrita em andamento, nunca confirme depois.
    if reply.send(result).is_err() || failed {
        Err(DbError::Aborted)
    } else {
        Ok(())
    }
}

#[cfg(feature = "postgres")]
#[async_trait]
impl Executor for arara_db::Postgres {
    async fn begin_unit(&self) -> Result<Transaction> {
        self.open().await
    }
    fn dialect(&self) -> Dialect {
        Dialect::Postgres
    }
    async fn run(&self, stmt: Statement) -> Result<Outcome> {
        crate::pg::run(self, &stmt).await
    }
}
#[cfg(feature = "postgres")]
#[async_trait]
impl Driver for arara_db::Postgres {
    async fn open(&self) -> Result<Transaction> {
        let db = self.clone();
        let (ready, wait) = oneshot::channel();
        let (send, mut recv) = mpsc::channel(1);
        let handle = tokio::spawn(async move {
            db.transaction(async move |tx| {
                ready.send(()).map_err(|_| DbError::Aborted)?;
                while let Some(command) = recv.recv().await {
                    match command {
                        Command::Run(stmt, reply) => {
                            answer(reply, crate::pg::run_tx(tx, &stmt).await)?
                        }
                        Command::Commit => return Ok(()),
                        Command::Rollback => break,
                    }
                }
                Err(DbError::Aborted)
            })
            .await
        });
        start(self.dialect(), send, wait, handle).await
    }
}

#[cfg(feature = "oracle")]
#[async_trait]
impl Executor for arara_db::Oracle {
    async fn begin_unit(&self) -> Result<Transaction> {
        self.open().await
    }
    fn dialect(&self) -> Dialect {
        Dialect::Oracle
    }
    async fn run(&self, stmt: Statement) -> Result<Outcome> {
        let tx = self.open().await?;
        match tx.run(stmt).await {
            Ok(v) => {
                tx.commit().await?;
                Ok(v)
            }
            Err(e) => {
                tx.rollback().await?;
                Err(e)
            }
        }
    }
}

#[cfg(feature = "oracle")]
#[async_trait]
impl Driver for arara_db::Oracle {
    async fn open(&self) -> Result<Transaction> {
        let db = self.clone();
        let (ready, wait) = oneshot::channel();
        let (send, mut recv) = mpsc::channel(1);
        let handle = tokio::spawn(async move {
            // Oracle::transaction isola a sessão OCI em spawn_blocking. Apenas
            // essa tarefa usa blocking_recv, sem bloquear o reactor do Tokio.
            db.transaction(move |conn| {
                ready.send(()).map_err(|_| DbError::Aborted)?;
                while let Some(command) = recv.blocking_recv() {
                    match command {
                        Command::Run(stmt, reply) => answer(reply, crate::ora::run(conn, &stmt))?,
                        Command::Commit => return Ok(()),
                        Command::Rollback => break,
                    }
                }
                Err(DbError::Aborted)
            })
            .await
        });
        start(self.dialect(), send, wait, handle).await
    }
}

/// Mantém o commit do lote e dos callbacks de escrita sob um único dono.
/// O drop de uma unidade incompleta impede commit mesmo se o chamador
/// capturar o erro ou cancelar o Future dentro de uma transação externa.
pub(crate) struct Unit<'a> {
    parent: &'a dyn Executor,
    owned: Option<Transaction>,
    armed: bool,
}

impl<'a> Unit<'a> {
    pub(crate) async fn begin(parent: &'a dyn Executor) -> Result<Self> {
        let owned = if parent.in_transaction() {
            None
        } else {
            Some(parent.begin_unit().await?)
        };
        Ok(Self {
            parent,
            owned,
            armed: true,
        })
    }

    pub(crate) async fn write<M: Model>(parent: &'a dyn Executor) -> Result<Self> {
        if M::HOOKS.is_some() {
            Self::begin(parent).await
        } else {
            Ok(Self {
                parent,
                owned: None,
                armed: false,
            })
        }
    }

    pub(crate) fn executor(&self) -> &dyn Executor {
        match &self.owned {
            Some(tx) => tx,
            None => self.parent,
        }
    }

    pub(crate) async fn finish<T>(mut self, result: Result<T>) -> Result<T> {
        if let Some(tx) = self.owned.take() {
            self.armed = false;
            return match result {
                Ok(value) => {
                    tx.commit().await?;
                    Ok(value)
                }
                Err(operation) => match tx.rollback().await {
                    Ok(()) => Err(operation),
                    Err(rollback) => Err(Error::Rollback {
                        operation: Box::new(operation),
                        rollback: Box::new(rollback),
                    }),
                },
            };
        }
        if result.is_ok() {
            self.armed = false;
        }
        result
    }
}

impl Drop for Unit<'_> {
    fn drop(&mut self) {
        if self.armed && self.owned.is_none() {
            self.parent.mark_failed();
        }
    }
}
