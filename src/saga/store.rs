use super::{Error, Intent, Key, Result, Saga, State, Status};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use std::{env, path::Path, sync::Arc, time::Duration};
use tokio::{sync::Mutex, task::spawn_blocking};

#[cfg(feature = "saga-sql")]
mod sql;

const DDL: &str = "
CREATE TABLE IF NOT EXISTS arara_sagas_v1 (
    tenant TEXT NOT NULL,
    workflow TEXT NOT NULL,
    saga_id TEXT NOT NULL,
    body TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN (
        'running','pending','compensating','failed','completed','compensated'
    )),
    steps_done INTEGER NOT NULL,
    steps_total INTEGER NOT NULL,
    owner TEXT,
    lease_until INTEGER NOT NULL,
    retry_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (tenant,workflow,saga_id)
);
CREATE INDEX IF NOT EXISTS arara_sagas_ready_v1
    ON arara_sagas_v1(tenant,workflow,updated_at)
    WHERE status IN ('running','compensating','pending');
CREATE INDEX IF NOT EXISTS arara_sagas_recent_v1 ON arara_sagas_v1(updated_at);
CREATE INDEX IF NOT EXISTS arara_sagas_status_v1 ON arara_sagas_v1(status);
";

#[derive(Clone)]
pub struct SagaStore(Backend);

#[derive(Clone)]
enum Backend {
    Local(Arc<Mutex<Connection>>),
    #[cfg(feature = "saga-sql")]
    Sql(sql::Store),
}

#[derive(Debug, Serialize)]
pub struct SagaSummary {
    pub workflow: String,
    pub status: String,
    pub steps_done: u64,
    pub steps_total: u64,
    /// Segundos desde a época Unix.
    pub updated_at: i64,
}

#[derive(Default, Debug, Serialize)]
pub struct SagaSnapshot {
    pub running: u64,
    pub pending: u64,
    pub compensating: u64,
    pub failed: u64,
    pub completed: u64,
    pub compensated: u64,
    pub recent: Vec<SagaSummary>,
}

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Pending => "pending",
            Self::Compensating => "compensating",
            Self::Failed => "failed",
            Self::Completed => "completed",
            Self::Compensated => "compensated",
        }
    }
}

impl SagaStore {
    /// Abre o diário apontado por `ARARA_SAGA_PATH`. Sem a variável, retorna `None`.
    pub async fn from_env() -> Result<Option<Self>> {
        match env::var_os("ARARA_SAGA_PATH") {
            Some(path) => Self::open(path).await.map(Some),
            None => Ok(None),
        }
    }

    /// Abre ou cria um arquivo SQLite local. A aplicação deve proteger o
    /// diretório e garantir sua persistência após reinícios.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_owned();
        if path.as_os_str().is_empty()
            || path == Path::new(":memory:")
            || path.to_string_lossy().starts_with("file:")
        {
            return Err(Error::Configuration);
        }
        spawn_blocking(move || {
            let db = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_CREATE
                    | OpenFlags::SQLITE_OPEN_NO_MUTEX
                    | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )?;
            db.busy_timeout(Duration::from_secs(2))?;
            db.execute_batch("PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF;")?;
            db.execute_batch(DDL)?;
            Ok(Self(Backend::Local(Arc::new(Mutex::new(db)))))
        })
        .await
        .map_err(|_| Error::Storage)?
    }

    async fn with_db<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let db = match &self.0 {
            Backend::Local(db) => db.clone(),
            #[cfg(feature = "saga-sql")]
            Backend::Sql(_) => return Err(Error::Configuration),
        };
        let mut db = db.lock_owned().await;
        spawn_blocking(move || work(&mut db))
            .await
            .map_err(|_| Error::Storage)?
    }

    /// A transação curta de reserva termina antes de chamar o código do usuário.
    /// A identidade do dono impede que uma tarefa atrasada sobrescreva a retomada.
    pub(super) async fn claim(
        &self,
        key: &Key,
        saga: &Saga,
        intent: Intent,
        owner: &str,
        lease: u64,
    ) -> Result<(State, bool)> {
        let plan: Vec<String> = saga.steps.iter().map(|s| s.name.clone()).collect();
        #[cfg(feature = "saga-sql")]
        if let Backend::Sql(db) = &self.0 {
            return db.claim(key, plan, intent, owner, lease).await;
        }
        let key = key.clone();
        let owner = owner.to_owned();
        self.with_db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let saved: Option<(String, bool, bool)> = tx
                .query_row(
                    "SELECT body, lease_until > unixepoch(), retry_at > unixepoch()
                     FROM arara_sagas_v1 WHERE tenant=? AND workflow=? AND saga_id=?",
                    params![key.tenant, key.workflow, key.id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let (state, claimed) = prepare(saved, plan, intent)?;
            if !claimed {
                return Ok((state, false));
            }
            let body = encode(&state)?;
            tx.execute(
                "INSERT INTO arara_sagas_v1
                    (tenant,workflow,saga_id,body,status,steps_done,steps_total,owner,lease_until,retry_at,updated_at)
                 VALUES (?,?,?,?,?,?,?,?,unixepoch()+?,0,unixepoch())
                 ON CONFLICT(tenant,workflow,saga_id) DO UPDATE SET
                    body=excluded.body,status=excluded.status,owner=excluded.owner,
                    lease_until=excluded.lease_until,retry_at=0,updated_at=excluded.updated_at",
                params![
                    key.tenant, key.workflow, key.id, body, state.status.name(),
                    state.outputs.len(), state.plan.len(), owner, lease,
                ],
            )?;
            tx.commit()?;
            Ok((state, true))
        })
        .await
    }

    pub(super) async fn persist(
        &self,
        key: &Key,
        state: &State,
        owner: &str,
        lease: u64,
    ) -> Result<()> {
        #[cfg(feature = "saga-sql")]
        if let Backend::Sql(db) = &self.0 {
            return db.persist(key, state, owner, lease).await;
        }
        let body = encode(state)?;
        let key = key.clone();
        let owner = owner.to_owned();
        let active = state.next_step().is_some();
        let status = state.status.name();
        let done = state.outputs.len();
        let delay = retry_delay(state);
        self.with_db(move |db| {
            let changed = db.execute(
                "UPDATE arara_sagas_v1
                 SET body=?1,status=?2,steps_done=?3,retry_at=unixepoch()+?4,updated_at=unixepoch(),
                     owner=CASE WHEN ?5 THEN ?6 ELSE NULL END,
                     lease_until=CASE WHEN ?5 THEN unixepoch()+?7 ELSE 0 END
                 WHERE owner=?6 AND lease_until>unixepoch() AND tenant=?8 AND workflow=?9 AND saga_id=?10",
                params![body, status, done, delay, active, owner, lease, key.tenant, key.workflow, key.id],
            )?;
            if changed != 1 {
                return Err(Error::LeaseLost);
            }
            Ok(())
        })
        .await
    }

    pub(super) async fn ready(
        &self,
        workflow: &str,
        tenant: &str,
        limit: usize,
    ) -> Result<Vec<String>> {
        #[cfg(feature = "saga-sql")]
        if let Backend::Sql(db) = &self.0 {
            return db.ready(workflow, tenant, limit).await;
        }
        let workflow = workflow.to_owned();
        let tenant = tenant.to_owned();
        self.with_db(move |db| {
            let mut stmt = db.prepare(
                "SELECT saga_id FROM arara_sagas_v1 WHERE tenant=? AND workflow=?
                 AND status IN ('running','compensating','pending')
                 AND lease_until <= unixepoch() AND retry_at <= unixepoch()
                 ORDER BY updated_at, rowid LIMIT ?",
            )?;
            let ids = stmt.query_map(params![tenant, workflow, limit], |row| row.get(0))?;
            Ok(ids.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Agrega todos os tenants. O painel não recebe IDs, dados de entrada,
    /// chaves de idempotência ou os resultados das etapas.
    pub async fn snapshot(&self) -> Result<SagaSnapshot> {
        #[cfg(feature = "saga-sql")]
        if let Backend::Sql(db) = &self.0 {
            return db.snapshot().await;
        }
        self.with_db(|db| {
            let tx = db.transaction()?;
            let mut result = SagaSnapshot::default();
            {
                let mut stmt =
                    tx.prepare("SELECT status,count(*) FROM arara_sagas_v1 GROUP BY status")?;
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let count = row.get(1)?;
                    result.record(&row.get::<_, String>(0)?, count)?;
                }
            }
            let mut recent = tx.prepare(
                "SELECT workflow,status,steps_done,steps_total,updated_at FROM arara_sagas_v1
                 ORDER BY updated_at DESC, rowid DESC LIMIT 20",
            )?;
            result.recent = recent
                .query_map([], |row| {
                    Ok(SagaSummary {
                        workflow: row.get(0)?,
                        status: row.get(1)?,
                        steps_done: row.get(2)?,
                        steps_total: row.get(3)?,
                        updated_at: row.get(4)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(result)
        })
        .await
    }
}

impl SagaSnapshot {
    fn record(&mut self, status: &str, count: u64) -> Result<()> {
        match status {
            "running" => self.running = count,
            "pending" => self.pending = count,
            "compensating" => self.compensating = count,
            "failed" => self.failed = count,
            "completed" => self.completed = count,
            "compensated" => self.compensated = count,
            _ => return Err(Error::Corrupt),
        }
        Ok(())
    }
}

fn retry_delay(state: &State) -> i64 {
    if state.status == Status::Pending {
        1_i64 << state.attempt.saturating_sub(1).min(8)
    } else {
        0
    }
}

fn encode(state: &State) -> Result<String> {
    serde_json::to_string(state).map_err(|_| Error::Payload)
}

fn prepare(
    saved: Option<(String, bool, bool)>,
    plan: Vec<String>,
    intent: Intent,
) -> Result<(State, bool)> {
    let Some((body, leased, delayed)) = saved else {
        let Intent::Start(input) = intent else {
            return Err(Error::NotFound);
        };
        let state = State {
            plan,
            input,
            outputs: Default::default(),
            rejected_step: None,
            attempt: 1,
            status: Status::Running,
        };
        return Ok((state, true));
    };
    let mut state: State = serde_json::from_str(&body).map_err(|_| Error::Corrupt)?;
    if state.plan != plan || matches!(&intent, Intent::Start(input) if input != &state.input) {
        return Err(Error::Conflict);
    }
    // A consulta do lote e a reserva são separadas. Outra instância pode
    // ter concluído o trabalho ou marcado uma falha nesse intervalo.
    let skip = delayed || state.status == Status::Failed || state.status.terminal();
    if leased || (matches!(intent, Intent::Recover) && skip) {
        return Err(Error::Busy);
    }
    if state.outputs.len() > plan.len()
        || plan
            .iter()
            .take(state.outputs.len())
            .any(|step| !state.outputs.contains_key(step))
    {
        return Err(Error::Corrupt);
    }
    if state.status.terminal() || matches!(intent, Intent::Start(_)) {
        return Ok((state, false));
    }
    state.status = match state.status {
        Status::Pending => Status::Running,
        Status::Failed => Status::Compensating,
        other => other,
    };
    if state.next_step().is_none() {
        return Err(Error::Corrupt);
    }
    state.attempt = state.attempt.saturating_add(1);
    Ok((state, true))
}
