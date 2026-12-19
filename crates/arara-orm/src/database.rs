use crate::{Dialect, Error, Model, Outcome, Query, Result, Statement};
use arara_db::DbError;
use async_trait::async_trait;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    sync::{RwLock, mpsc, oneshot},
    task::JoinHandle,
};

/// API de baixo nível para uma base ou transação. Um executor falso também pode
/// capturar o SQL renderizado sem carregar uma biblioteca de banco nativa.
#[async_trait]
pub trait Executor: Send + Sync {
    fn dialect(&self) -> Dialect;
    fn schema_name(&self) -> Option<&str> {
        None
    }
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
        let result = work(&tx).await;
        tx.finish_work(result).await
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
    Run {
        stmt: Statement,
        reply: oneshot::Sender<Result<Outcome>>,
        nested: bool,
    },
    Commit,
    Rollback,
}

/// Mantém uma conexão exclusiva no driver. Sem Commit explícito, fechar o
/// canal (inclusive ao descartar o handle) cancela a transação no worker.
#[must_use = "use commit ou rollback ao concluir a transação"]
pub struct Transaction {
    pub(crate) schema: Option<Arc<str>>,
    dialect: Dialect,
    send: mpsc::Sender<Command>,
    failed: AtomicBool,
    // Apenas o nível raiz é dono do worker e pode encerrar a sessão.
    done: Option<JoinHandle<arara_db::DbResult<()>>>,
    depth: u32,
    access: RwLock<()>,
}

/// A desistência de uma Future pode ocorrer após o envio do SQL, até mesmo
/// entre a resposta do worker e a leitura do resultado. Invalide o nível
/// responsável caso a execução não chegue ao estado conhecido de conclusão.
struct AbortGuard<'a> {
    failed: &'a AtomicBool,
    armed: bool,
}
impl<'a> AbortGuard<'a> {
    fn new(failed: &'a AtomicBool) -> Self {
        Self {
            failed,
            armed: true,
        }
    }
    fn complete(mut self) {
        self.armed = false;
    }
}
impl Drop for AbortGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.failed.store(true, Ordering::Release);
        }
    }
}

fn savepoint_end(dialect: Dialect, depth: u32, failed: bool) -> impl Iterator<Item = String> {
    let rollback = failed.then(|| format!("ROLLBACK TO SAVEPOINT arara_sp_{depth}"));
    let release =
        (dialect == Dialect::Postgres).then(|| format!("RELEASE SAVEPOINT arara_sp_{depth}"));
    rollback.into_iter().chain(release)
}

impl Transaction {
    pub(crate) async fn finish_work<T>(self, result: Result<T>) -> Result<T> {
        match result {
            Ok(result) => {
                self.commit().await?;
                Ok(result)
            }
            Err(operation) => match self.rollback().await {
                Ok(()) => Err(operation),
                Err(rollback) => Err(Error::Rollback {
                    operation: Box::new(operation),
                    rollback: Box::new(rollback),
                }),
            },
        }
    }
    pub fn model<M: Model>(&self) -> Query<'_, M> {
        Query::new(self)
    }
    /// Delimita uma transação aninhada na mesma conexão. A closure recebe
    /// um handle próprio. Para continuar após falha, trate o erro retornado
    /// por este método no nível pai. Só o commit da raiz torna os dados duráveis.
    /// Reserve estes escopos a DML e consultas, sem DDL ou controle SQL manual.
    pub async fn savepoint<T>(
        &self,
        work: impl AsyncFnOnce(&Transaction) -> Result<T>,
    ) -> Result<T> {
        // Evite intercalar comandos do pai enquanto o filho controla a conexão.
        // Em vez de esperar por si próprio, um uso do handle errado falha logo.
        let _exclusive = self
            .access
            .try_write()
            .map_err(|_| Error::Invalid("transação em uso por outra operação"))?;
        if self.failed.load(Ordering::Acquire) {
            return Err(Error::RollbackOnly);
        }
        let depth = self
            .depth
            .checked_add(1)
            .ok_or(Error::Invalid("limite de níveis de transação"))?;
        let guard = AbortGuard::new(&self.failed);
        self.control(format!("SAVEPOINT arara_sp_{depth}")).await?;
        let child = Transaction {
            schema: self.schema.clone(),
            dialect: self.dialect,
            send: self.send.clone(),
            failed: AtomicBool::new(false),
            depth,
            access: RwLock::new(()),
            done: None,
        };
        let result = match work(&child).await {
            Ok(_) if child.failed.load(Ordering::Acquire) => Err(Error::RollbackOnly),
            result => result,
        };
        for sql in savepoint_end(self.dialect, depth, result.is_err()) {
            if let Err(error) = self.control(sql).await {
                return match result {
                    Ok(_) => Err(error),
                    Err(operation) => Err(Error::Rollback {
                        operation: Box::new(operation),
                        rollback: Box::new(error),
                    }),
                };
            }
        }
        guard.complete();
        result
    }

    /// Equivale a [Transaction::savepoint], com a mesma sintaxe de [Database::transaction].
    pub async fn transaction<T>(
        &self,
        work: impl AsyncFnOnce(&Transaction) -> Result<T>,
    ) -> Result<T> {
        self.savepoint(work).await
    }

    async fn control(&self, sql: String) -> Result<()> {
        // Um erro de controle encerra o worker. Só DML dentro de um
        // savepoint ativo pode falhar e prosseguir para ROLLBACK TO.
        self.dispatch(Statement::new(sql, vec![], vec![]), false)
            .await?;
        Ok(())
    }

    async fn dispatch(&self, stmt: Statement, nested: bool) -> Result<Outcome> {
        let (reply, recv) = oneshot::channel();
        self.send
            .send(Command::Run {
                stmt,
                reply,
                nested,
            })
            .await
            .map_err(|_| Error::RollbackOnly)?;
        recv.await.map_err(|_| Error::RollbackOnly)?
    }

    pub async fn commit(self) -> Result<()> {
        self.finish(true).await
    }
    pub async fn rollback(self) -> Result<()> {
        self.finish(false).await
    }

    async fn finish(self, commit: bool) -> Result<()> {
        let done = self
            .done
            .ok_or(Error::Invalid("apenas a raiz encerra a transação"))?;
        let end = if commit && !self.failed.load(Ordering::Acquire) {
            Command::Commit
        } else {
            Command::Rollback
        };
        let _ = self.send.send(end).await;
        let result = done.await.map_err(|_| DbError::Worker)?;
        match result {
            Err(DbError::Aborted) if !commit => Ok(()),
            Err(DbError::Aborted) => Err(Error::RollbackOnly),
            other => other.map_err(Into::into),
        }
    }
}

#[async_trait]
impl Executor for Transaction {
    fn schema_name(&self) -> Option<&str> {
        self.schema.as_deref()
    }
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
        let _active = self
            .access
            .try_read()
            .map_err(|_| Error::Invalid("use o handle do savepoint ativo"))?;
        if self.failed.load(Ordering::Acquire) {
            return Err(Error::RollbackOnly);
        }
        let guard = AbortGuard::new(&self.failed);
        #[cfg(feature = "telemetry")]
        let op = crate::telemetry::operation(&stmt.sql);
        let request = self.dispatch(stmt, self.depth > 0);
        #[cfg(feature = "telemetry")]
        let request = crate::telemetry::observe(self.dialect(), op, request);
        let out = request.await?;
        guard.complete();
        Ok(out)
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
        schema: None,
        failed: AtomicBool::new(false),
        dialect,
        send,
        depth: 0,
        access: RwLock::new(()),
        done: Some(done),
    })
}

#[cfg(any(feature = "postgres", feature = "oracle"))]
fn answer(
    reply: oneshot::Sender<Result<Outcome>>,
    result: Result<Outcome>,
    nested: bool,
) -> arara_db::DbResult<()> {
    let failed = result.is_err();
    // No escopo interno a aplicação recebe o erro, desabilita novos comandos
    // desse handle e executa ROLLBACK TO na mesma sessão.
    if reply.send(result).is_err() || (failed && !nested) {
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
        let request = crate::pg::run(self, &stmt);
        #[cfg(feature = "telemetry")]
        let request = crate::telemetry::observe(self.dialect(), &stmt.sql, request);
        request.await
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
                        Command::Run {
                            stmt,
                            reply,
                            nested,
                        } => answer(reply, crate::pg::run_tx(tx, &stmt).await, nested)?,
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
                        Command::Run {
                            stmt,
                            reply,
                            nested,
                        } => answer(reply, crate::ora::run(conn, &stmt), nested)?,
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

#[cfg(test)]
mod savepoint_tests {
    use super::*;

    #[test]
    fn postgres_releases_the_name_after_success_or_rollback() {
        let commands = |fail| savepoint_end(Dialect::Postgres, 7, fail).collect::<Vec<_>>();
        assert_eq!(commands(false), ["RELEASE SAVEPOINT arara_sp_7"]);
        assert_eq!(
            commands(true),
            [
                "ROLLBACK TO SAVEPOINT arara_sp_7",
                "RELEASE SAVEPOINT arara_sp_7"
            ]
        );
    }

    #[test]
    fn oracle_reuses_the_depth_and_never_releases() {
        assert_eq!(savepoint_end(Dialect::Oracle, 3, false).count(), 0);
        assert_eq!(
            savepoint_end(Dialect::Oracle, 3, true).collect::<Vec<_>>(),
            ["ROLLBACK TO SAVEPOINT arara_sp_3"]
        );
    }

    #[test]
    fn abandoning_a_guard_poison_only_its_scope() {
        let failed = AtomicBool::new(false);
        AbortGuard::new(&failed).complete();
        assert!(!failed.load(Ordering::Acquire));
        drop(AbortGuard::new(&failed));
        assert!(failed.load(Ordering::Acquire));
    }
}
