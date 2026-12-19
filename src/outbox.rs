//! Outbox transacional e deduplicação no consumidor.
//!
//! Grave a mudança de domínio e o evento na mesma [Transaction]. O worker
//! reserva um evento por vez e não mantém uma conexão durante a publicação.
//! O transporte pode reenviar o mesmo ID. Para efeitos no banco, use
//! [Outbox::consume_once]. Veja também o exemplo e docs/outbox.md.

mod dispatcher;
mod sql;
use crate::{
    durable::{DurableBus, Event},
    orm::{
        Database, Dialect, Error, Executor, Json, Kind, Model, Result, Schema, Statement,
        Transaction, Value, automigrate::Plan,
    },
};
pub use dispatcher::Dispatcher;
use serde::Serialize;
use std::{future::Future, sync::Arc, time::Duration};
use tokio::time::timeout;

const PENDING: i32 = 0;
const RETRYING: i32 = 1;
const PUBLISHED: i32 = 2;
const DEAD: i32 = 3;
const DELIVERING: i32 = 4;
const MAX_FAILURES: i32 = 12;
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(15);
const LEASE_MS: i64 = 30_000;

#[derive(Model)]
#[arara(table = "arara_outbox")]
struct Entry {
    id: String,
    tenant_id: String,
    envelope: Json,
    state_code: i32,
    attempts: i32,
    due_ms: Option<i64>,
    lease_token: Option<String>,
    created_ms: i64,
    finished_ms: Option<i64>,
}

#[derive(Model)]
#[arara(table = "arara_inbox")]
struct Receipt {
    id: String,
    received_ms: i64,
}

/// Quantidades persistidas. O contador de publicação inclui somente as
/// confirmações do broker registradas com sucesso no banco.
#[derive(Debug, Clone, Copy, Serialize, Default, PartialEq, Eq)]
pub struct Stats {
    pub pending: u64,
    pub retrying: u64,
    pub delivering: u64,
    pub published: u64,
    pub dead: u64,
}

/// Resultado de uma tentativa de envio.
#[derive(Debug, PartialEq, Eq)]
pub enum Dispatch {
    Idle,
    Published,
    Retry,
    Dead,
    /// Outro processo já retomou a reserva. A confirmação antiga foi ignorada.
    Superseded,
}

/// Uma fila de saída e uma caixa de recibos no escopo de um tenant.
#[derive(Clone)]
pub struct Outbox {
    db: Database,
    schema: Option<Schema>,
    tenant: Arc<str>,
}

struct Claim {
    id: String,
    lease: String,
    envelope: Json,
    attempts: i32,
}

fn name_valid(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn backoff(failures: i32) -> i64 {
    1_000 * (1_i64 << (failures - 1).clamp(0, 9)).min(300)
}

impl Outbox {
    /// Selecione apenas schemas e tenants previamente autorizados.
    pub fn new(db: Database, tenant: &str, schema: Option<&str>) -> Result<Self> {
        if !name_valid(tenant) {
            return Err(Error::Invalid("tenant da outbox inválido"));
        }
        let schema = schema.map(|name| db.schema(name)).transpose()?;
        Ok(Self {
            db,
            tenant: tenant.into(),
            schema,
        })
    }

    pub fn tenant(&self) -> &str {
        &self.tenant
    }

    fn schema_name(&self) -> Option<&str> {
        self.schema.as_ref().map(Schema::name)
    }

    fn sql(&self) -> sql::Sql {
        sql::Sql::new(self.db.dialect(), self.schema_name())
    }

    /// Exibe o DDL sem modificar os objetos.
    pub async fn plan(&self) -> Result<Plan> {
        self.migration(false).await
    }

    /// Aplica as duas tabelas e o índice. Execute fora de transações de negócio.
    pub async fn migrate(&self) -> Result<Plan> {
        self.migration(true).await
    }

    async fn model_plan<M: Model>(&self, apply: bool) -> Result<Plan> {
        match (&self.schema, apply) {
            (Some(scope), true) => scope.auto_migrate::<M>().await,
            (Some(scope), false) => scope.plan_migration::<M>().await,
            (None, true) => self.db.auto_migrate::<M>().await,
            (None, false) => self.db.plan_migration::<M>().await,
        }
    }

    async fn migration(&self, apply: bool) -> Result<Plan> {
        let mut plan = self.model_plan::<Entry>(apply).await?;
        plan.statements
            .extend(self.model_plan::<Receipt>(apply).await?.statements);
        let sql = self.sql();
        let outcome = self.db.run(sql.index_exists()).await?;
        if outcome.rows == [vec![Value::I64(0)]] {
            let ddl = sql.create_index();
            if apply {
                self.db.run(Statement::new(&ddl, vec![], vec![])).await?;
            }
            plan.statements.push(ddl);
        } else if outcome.rows != [vec![Value::I64(1)]] {
            return Err(Error::Decode);
        }
        Ok(plan)
    }

    /// Reserva uma conexão e usa o mesmo schema nos modelos e na outbox.
    pub async fn transaction<T>(
        &self,
        work: impl AsyncFnOnce(&Transaction) -> Result<T>,
    ) -> Result<T> {
        match &self.schema {
            Some(scope) => scope.transaction(work).await,
            None => self.db.transaction(work).await,
        }
    }

    fn validate(&self, event: &Event) -> Result<()> {
        if event.tenant != self.tenant.as_ref() || event.validate().is_err() {
            return Err(Error::Invalid("evento inválido ou de outro tenant"));
        }
        Ok(())
    }

    /// Obrigatoriamente dentro da transação de negócio. Uma falha invalida
    /// a transação mesmo se o chamador descartar o resultado.
    pub async fn enqueue(&self, tx: &Transaction, event: &Event) -> Result<()> {
        let result = self.insert(tx, event).await;
        if result.is_err() {
            tx.mark_failed();
        }
        result
    }

    async fn insert(&self, tx: &Transaction, event: &Event) -> Result<()> {
        if tx.schema_name() != self.schema_name() || tx.dialect() != self.db.dialect() {
            return Err(Error::Invalid("transação fora do escopo da outbox"));
        }
        self.validate(event)?;
        let envelope = serde_json::to_value(event).map_err(|_| Error::Decode)?;
        if tx.dialect() == Dialect::Oracle && envelope.to_string().len() > 4000 {
            return Err(Error::Invalid("envelope maior que 4.000 bytes no Oracle"));
        }
        let id = format!("{}:{}", self.tenant, event.id);
        let result = tx
            .run(self.sql().insert(id, &self.tenant, envelope))
            .await?;
        if result.affected != 1 {
            return Err(Error::Decode);
        }
        Ok(())
    }

    /// Executa o efeito no banco e persiste o recibo na mesma transação.
    /// Retorna false quando o consumidor já processou este evento neste tenant.
    pub async fn consume_once(
        &self,
        consumer: &str,
        event: &Event,
        effect: impl AsyncFnOnce(&Transaction) -> Result<()>,
    ) -> Result<bool> {
        self.validate(event)?;
        if !name_valid(consumer) {
            return Err(Error::Invalid("nome de consumidor inválido"));
        }
        let key = format!("{}:{consumer}:{}", self.tenant, event.id);
        let insert = self.sql().receipt(&key);
        self.transaction(async move |tx| {
            // O recibo concorre pela chave única. Um erro de unicidade no
            // PostgreSQL exige ROLLBACK TO antes de poder verificar a chave.
            match tx.savepoint(async |nested| nested.run(insert).await).await {
                Ok(result) if result.affected == 1 => {}
                Ok(_) => return Err(Error::Decode),
                Err(err) => {
                    if tx.model::<Receipt>().get(key).await?.is_some() {
                        return Ok(false);
                    }
                    return Err(err);
                }
            }
            effect(tx).await?;
            Ok(true)
        })
        .await
    }

    async fn claim(&self) -> Result<Option<Claim>> {
        let sql = self.sql();
        self.transaction(async |tx| {
            let mut candidates = tx.run(sql.candidates(&self.tenant)).await?.rows;
            if tx.dialect() == Dialect::Oracle {
                // Oracle não permite FETCH FIRST junto com FOR UPDATE.
                // Revalide cada candidato no momento da reserva exclusiva.
                let mut locked = vec![];
                for row in candidates {
                    let [Value::Text(id)] = row.as_slice() else {
                        return Err(Error::Decode);
                    };
                    locked = tx.run(sql.oracle_lock(&self.tenant, id)).await?.rows;
                    if !locked.is_empty() {
                        break;
                    }
                }
                candidates = locked;
            }
            let Some(mut row) = candidates.pop() else {
                return Ok(None);
            };
            let (Some(Value::I32(attempts)), Some(Value::Json(envelope)), Some(Value::Text(id))) =
                (row.pop(), row.pop(), row.pop())
            else {
                return Err(Error::Decode);
            };
            let lease = format!("{:032x}", rand::random::<u128>());
            if tx.run(sql.reserve(&id, &lease)).await?.affected != 1 {
                return Err(Error::Decode);
            }
            Ok(Some(Claim {
                id,
                lease,
                envelope,
                attempts,
            }))
        })
        .await
    }

    /// Publica um evento pelo barramento persistente e registra a confirmação.
    pub async fn dispatch_once(&self, bus: &DurableBus) -> Result<Dispatch> {
        self.dispatch_with(|event| async move { bus.publish(&event).await })
            .await
    }

    /// Para um transporte próprio. O Future deve retornar Ok apenas depois
    /// de receber a confirmação do broker. Mantém o ID nas retentativas.
    pub async fn dispatch_with<F, E>(&self, publish: impl FnOnce(Event) -> F) -> Result<Dispatch>
    where
        F: Future<Output = std::result::Result<(), E>>,
    {
        let Some(claim) = self.claim().await? else {
            return Ok(Dispatch::Idle);
        };
        let mut failures = claim.attempts;
        let event = serde_json::from_value::<Event>(claim.envelope)
            .ok()
            .filter(|e| {
                self.validate(e).is_ok() && claim.id == format!("{}:{}", self.tenant, e.id)
            });
        let (state, result) = match event {
            None => (DEAD, Dispatch::Dead),
            Some(event) => match timeout(PUBLISH_TIMEOUT, publish(event)).await {
                Ok(Ok(_)) => (PUBLISHED, Dispatch::Published),
                _ => {
                    failures = failures.saturating_add(1);
                    if failures >= MAX_FAILURES {
                        (DEAD, Dispatch::Dead)
                    } else {
                        (RETRYING, Dispatch::Retry)
                    }
                }
            },
        };
        let finish = self.sql().finish(&claim.id, &claim.lease, state, failures);
        match self.db.run(finish).await?.affected {
            0 => Ok(Dispatch::Superseded),
            1 => Ok(result),
            _ => Err(Error::Decode),
        }
    }

    pub async fn snapshot(&self) -> Result<Stats> {
        let mut stats = Stats::default();
        let sql = self.sql();
        for row in self.db.run(sql.snapshot(&self.tenant)).await?.rows {
            let [Value::I32(state), Value::I64(n)] = row.as_slice() else {
                return Err(Error::Decode);
            };
            let bucket = match *state {
                PENDING => &mut stats.pending,
                RETRYING => &mut stats.retrying,
                PUBLISHED => &mut stats.published,
                DEAD => &mut stats.dead,
                DELIVERING => &mut stats.delivering,
                _ => return Err(Error::Decode),
            };
            *bucket = u64::try_from(*n).map_err(|_| Error::Decode)?;
        }
        Ok(stats)
    }

    /// Reativa somente eventos em falha terminal do tenant atual.
    pub async fn retry_dead(&self) -> Result<u64> {
        Ok(self
            .db
            .run(self.sql().retry_dead(&self.tenant))
            .await?
            .affected)
    }
}
