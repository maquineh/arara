//! Diário compartilhado. As reservas são protegidas por chave primária,
//! bloqueio de linha e token por execução. O tempo vem do banco.
use super::{
    Backend, Error, Intent, Key, Result, SagaSnapshot, SagaStore, SagaSummary, State, encode,
    prepare, retry_delay,
};
use crate::orm::{self, Database, Dialect, Executor, Kind, Statement, Value, automigrate::Plan};
use std::{env, sync::Arc};

const TABLE: &str = "arara_sagas_v2";
const INDEX: &str = "arara_sagas_due_v2";
const COLUMNS: &str = "tenant_id,workflow,saga_id,payload,phase,steps_done,steps_total,lease_token,lease_until,retry_at,updated_at";

#[derive(Clone)]
pub(super) struct Store {
    db: Database,
    sql: Arc<Sql>,
}

impl From<orm::Error> for Error {
    fn from(_: orm::Error) -> Self {
        Error::Storage
    }
}

impl SagaStore {
    /// Instancia o coordenador sem alterar o banco. Um schema explícito deve
    /// existir e ser o mesmo em todas as réplicas e no processo de migração.
    pub fn sql(db: Database, schema: Option<&str>) -> Result<Self> {
        if let Some(name) = schema {
            db.schema(name).map_err(|_| Error::Configuration)?;
        }
        let sql = Arc::new(Sql::new(db.dialect(), schema));
        Ok(Self(Backend::Sql(Store { db, sql })))
    }

    /// Configura o backend compartilhado para plan/migrate sem abrir SQLite.
    pub fn from_sql_env(db: Database) -> Result<Option<Self>> {
        let enabled = match env::var("ARARA_SAGA_SQL").as_deref() {
            Ok("1") => true,
            Ok("0") | Err(env::VarError::NotPresent) => false,
            _ => return Err(Error::Configuration),
        };
        let schema = env::var_os("ARARA_SAGA_SCHEMA")
            .map(|name| name.into_string().map_err(|_| Error::Configuration))
            .transpose()?;
        if !enabled && schema.is_some() || enabled && env::var_os("ARARA_SAGA_PATH").is_some() {
            return Err(Error::Configuration);
        }
        if enabled {
            Self::sql(db, schema.as_deref()).map(Some)
        } else {
            Ok(None)
        }
    }

    /// Usa o pool da aplicação com `ARARA_SAGA_SQL=1`, ou o caminho SQLite.
    /// A inicialização SQL não cria tabelas. Verifique [Self::plan] antes.
    pub async fn configured(db: Database) -> Result<Option<Self>> {
        match Self::from_sql_env(db)? {
            Some(store) => Ok(Some(store)),
            None => Self::from_env().await,
        }
    }

    /// Indica se as reservas e o histórico são compartilhados pelo banco.
    pub fn is_distributed(&self) -> bool {
        matches!(self.0, Backend::Sql(_))
    }

    /// Lista as mudanças necessárias ao diário SQL. SQLite usa [Self::open].
    pub async fn plan(&self) -> orm::Result<Plan> {
        let Backend::Sql(store) = &self.0 else {
            return Err(orm::Error::Invalid(
                "o diário local é inicializado ao abrir",
            ));
        };
        let sql = &store.sql;
        let rows = store.db.run(sql.catalog()).await?.rows;
        let mut plan = Plan {
            table: TABLE,
            statements: vec![],
        };
        let [row] = rows.as_slice() else {
            return Err(orm::Error::Decode);
        };
        match row.as_slice() {
            [Value::I64(0), Value::I64(0), Value::I64(0)] => {
                plan.statements.push(sql.create_table());
                plan.statements.push(sql.create_index());
            }
            [Value::I64(1), Value::I64(1), Value::I64(index @ (0 | 1))] => {
                // Verifica também a presença de todas as colunas antes de servir.
                store
                    .db
                    .run(Statement::new(
                        format!("SELECT {COLUMNS} FROM {} WHERE 1=0", sql.table),
                        vec![],
                        vec![
                            Kind::Text,
                            Kind::Text,
                            Kind::Text,
                            Kind::Text,
                            Kind::Text,
                            Kind::I32,
                            Kind::I32,
                            Kind::Text,
                            Kind::I64,
                            Kind::I64,
                            Kind::I64,
                        ],
                    ))
                    .await?;
                if *index == 0 {
                    plan.statements.push(sql.create_index());
                }
            }
            _ => {
                return Err(orm::Error::Migration(
                    "chave primária ou catálogo do diário de sagas incompatível".into(),
                ));
            }
        }
        Ok(plan)
    }

    /// Aplica DDL aditivo em uma etapa exclusiva de implantação.
    pub async fn migrate(&self) -> orm::Result<Plan> {
        let plan = self.plan().await?;
        let Backend::Sql(store) = &self.0 else {
            unreachable!()
        };
        for ddl in &plan.statements {
            store.db.run(Statement::new(ddl, vec![], vec![])).await?;
        }
        if !plan.is_empty() && !self.plan().await?.is_empty() {
            return Err(orm::Error::Migration(
                "diário de sagas incompleto após a migração".into(),
            ));
        }
        Ok(plan)
    }
}

type Saved = (String, bool, bool);

impl Store {
    async fn lock(&self, tx: &orm::Transaction, key: &Key) -> Result<Option<Saved>> {
        let mut rows = tx.run(self.sql.lock(key)).await?.rows;
        let Some(mut row) = rows.pop() else {
            return Ok(None);
        };
        match (row.pop(), row.pop(), row.pop()) {
            (Some(Value::I32(delayed)), Some(Value::I32(leased)), Some(Value::Text(body)))
                if rows.is_empty() =>
            {
                Ok(Some((body, leased != 0, delayed != 0)))
            }
            _ => Err(Error::Corrupt),
        }
    }

    pub(super) async fn claim(
        &self,
        key: &Key,
        plan: Vec<String>,
        intent: Intent,
        owner: &str,
        lease: u64,
    ) -> Result<(State, bool)> {
        let tx = self.db.begin().await?;
        let saved = self.lock(&tx, key).await?;
        let first = saved.is_none();
        let (state, claimed) = prepare(saved, plan, intent)?;
        if claimed {
            if first {
                let insert = self.sql.insert(key, &state, owner, lease)?;
                // Dois criadores podem encontrar a chave ausente. O perdedor
                // reabre a linha vencedora depois de desfazer seu INSERT.
                match tx.savepoint(async |sp| sp.run(insert).await).await {
                    Ok(outcome) if outcome.affected == 1 => (),
                    Ok(_) => return Err(Error::Storage),
                    Err(_) => {
                        let saved = self.lock(&tx, key).await?.ok_or(Error::Storage)?;
                        let existing =
                            prepare(Some(saved), state.plan, Intent::Start(state.input))?;
                        tx.commit().await?;
                        return Ok(existing);
                    }
                }
            } else if tx
                .run(self.sql.update(key, &state, owner, lease, true)?)
                .await?
                .affected
                != 1
            {
                return Err(Error::Busy);
            }
        }
        tx.commit().await?;
        Ok((state, claimed))
    }

    pub(super) async fn persist(
        &self,
        key: &Key,
        state: &State,
        owner: &str,
        lease: u64,
    ) -> Result<()> {
        let write = self.sql.update(key, state, owner, lease, false)?;
        match self.db.run(write).await?.affected {
            1 => Ok(()),
            0 => Err(Error::LeaseLost),
            _ => Err(Error::Corrupt),
        }
    }

    pub(super) async fn ready(
        &self,
        workflow: &str,
        tenant: &str,
        limit: usize,
    ) -> Result<Vec<String>> {
        self.db
            .run(self.sql.ready(workflow, tenant, limit))
            .await?
            .rows
            .into_iter()
            .map(|mut row| match row.pop() {
                Some(Value::Text(id)) => Ok(id),
                _ => Err(Error::Corrupt),
            })
            .collect()
    }

    pub(super) async fn snapshot(&self) -> Result<SagaSnapshot> {
        let sql = &self.sql;
        let mut snapshot = SagaSnapshot::default();
        let groups = Statement::new(
            format!("SELECT phase,COUNT(*) FROM {} GROUP BY phase", sql.table),
            vec![],
            vec![Kind::Text, Kind::I64],
        );
        for row in self.db.run(groups).await?.rows {
            let [Value::Text(phase), Value::I64(total)] = row.as_slice() else {
                return Err(Error::Corrupt);
            };
            snapshot.record(phase, (*total).try_into().map_err(|_| Error::Corrupt)?)?;
        }
        let recent = Statement::new(
            format!(
                "SELECT workflow,phase,steps_done,steps_total,updated_at FROM {}
                ORDER BY updated_at DESC,tenant_id,workflow,saga_id {}",
                sql.table,
                sql.limit(20)
            ),
            vec![],
            vec![Kind::Text, Kind::Text, Kind::I32, Kind::I32, Kind::I64],
        );
        for row in self.db.run(recent).await?.rows {
            let [
                Value::Text(workflow),
                Value::Text(status),
                Value::I32(done),
                Value::I32(total),
                Value::I64(updated_at),
            ] = row.as_slice()
            else {
                return Err(Error::Corrupt);
            };
            snapshot.recent.push(SagaSummary {
                workflow: workflow.clone(),
                status: status.clone(),
                steps_done: (*done).try_into().map_err(|_| Error::Corrupt)?,
                steps_total: (*total).try_into().map_err(|_| Error::Corrupt)?,
                updated_at: *updated_at,
            });
        }
        Ok(snapshot)
    }
}

struct Sql {
    dialect: Dialect,
    table: String,
    schema: Option<String>,
    now: &'static str,
}

impl Sql {
    fn new(dialect: Dialect, schema: Option<&str>) -> Self {
        let table = schema.map_or_else(|| TABLE.into(), |s| format!("{s}.{TABLE}"));
        let now = match dialect {
            Dialect::Postgres => "FLOOR(EXTRACT(EPOCH FROM clock_timestamp()))::bigint",
            Dialect::Oracle => {
                "TRUNC((CAST(SYS_EXTRACT_UTC(SYSTIMESTAMP) AS DATE) - DATE '1970-01-01')*86400)"
            }
        };
        Self {
            dialect,
            table,
            schema: schema.map(str::to_owned),
            now,
        }
    }

    fn catalog(&self) -> Statement {
        let columns = vec![Kind::I64; 3];
        match self.dialect {
            Dialect::Postgres => Statement::new(
                "WITH target AS (
                     SELECT c.oid FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
                     WHERE c.oid=pg_catalog.to_regclass($1::text) AND c.relkind='r' AND c.relpersistence='p'
                       AND (position('.' IN $1::text)>0 OR n.nspname=current_schema)
                 )
                 SELECT (SELECT COUNT(*) FROM target),
                        (SELECT COUNT(*) FROM target t JOIN pg_catalog.pg_constraint k ON k.conrelid=t.oid
                         WHERE k.contype='p' AND NOT k.condeferrable
                           AND pg_catalog.pg_get_constraintdef(k.oid)='PRIMARY KEY (tenant_id, workflow, saga_id)'),
                        (SELECT COUNT(*) FROM target t JOIN pg_catalog.pg_index i ON i.indrelid=t.oid
                         JOIN pg_catalog.pg_class c ON i.indexrelid=c.oid
                         WHERE i.indisvalid AND c.relname='arara_sagas_due_v2')",
                vec![(&self.table).into()],columns),
            Dialect::Oracle => {
                let (owner, args) = match &self.schema {
                    Some(s) => (":1", vec![s.to_ascii_uppercase().into()]),
                    None => ("SYS_CONTEXT('USERENV','CURRENT_SCHEMA')", vec![]),
                };
                Statement::new(format!(
                    "WITH target AS (SELECT owner,table_name FROM sys.all_tables
                       WHERE owner={owner} AND table_name='ARARA_SAGAS_V2' AND temporary='N')
                     SELECT (SELECT COUNT(*) FROM target),
                            (SELECT COUNT(*) FROM target t JOIN sys.all_constraints k
                               ON k.owner=t.owner AND k.table_name=t.table_name
                             WHERE k.constraint_type='P' AND k.status='ENABLED' AND k.validated='VALIDATED'
                               AND k.deferrable='NOT DEFERRABLE'
                               AND (SELECT LISTAGG(c.column_name, ',') WITHIN GROUP (ORDER BY c.position)
                                    FROM sys.all_cons_columns c WHERE c.owner=k.owner AND c.constraint_name=k.constraint_name)
                                   ='TENANT_ID,WORKFLOW,SAGA_ID'),
                            (SELECT COUNT(*) FROM target t JOIN sys.all_indexes i ON i.table_owner=t.owner
                               AND i.table_name=t.table_name WHERE i.status='VALID' AND i.index_name='ARARA_SAGAS_DUE_V2')
                     FROM dual"), args, columns)
            }
        }
    }

    fn create_table(&self) -> String {
        let (name, payload, phase, count, owner, seconds) = match self.dialect {
            Dialect::Postgres => ("TEXT", "TEXT", "TEXT", "INTEGER", "TEXT", "BIGINT"),
            Dialect::Oracle => (
                "VARCHAR2(128 BYTE)",
                "CLOB",
                "VARCHAR2(16 BYTE)",
                "NUMBER(10)",
                "VARCHAR2(32 BYTE)",
                "NUMBER(19)",
            ),
        };
        format!(
            "CREATE TABLE {} (
            tenant_id {name} NOT NULL, workflow {name} NOT NULL, saga_id {name} NOT NULL,
            payload {payload} NOT NULL, phase {phase} NOT NULL, steps_done {count} NOT NULL,
            steps_total {count} NOT NULL, lease_token {owner}, lease_until {seconds} NOT NULL,
            retry_at {seconds} NOT NULL, updated_at {seconds} NOT NULL,
            PRIMARY KEY (tenant_id,workflow,saga_id),
            CHECK (phase IN ('running','pending','compensating','failed','completed','compensated'))
        )",
            self.table
        )
    }

    fn create_index(&self) -> String {
        let index = match (&self.schema, self.dialect) {
            (Some(schema), Dialect::Oracle) => format!("{schema}.{INDEX}"),
            _ => INDEX.into(),
        };
        format!(
            "CREATE INDEX {index} ON {} (tenant_id,workflow,updated_at,saga_id)",
            self.table
        )
    }

    fn limit(&self, n: usize) -> String {
        match self.dialect {
            Dialect::Postgres => format!("LIMIT {n}"),
            Dialect::Oracle => format!("FETCH FIRST {n} ROWS ONLY"),
        }
    }

    fn ready(&self, workflow: &str, tenant: &str, limit: usize) -> Statement {
        let mut b = Binds::new(self);
        let query = format!(
            "SELECT saga_id FROM {} WHERE tenant_id={} AND workflow={}
            AND phase IN ('running','pending','compensating')
            AND lease_until <= {} AND retry_at <= {} ORDER BY updated_at,saga_id {}",
            self.table,
            b.add(tenant),
            b.add(workflow),
            self.now,
            self.now,
            self.limit(limit)
        );
        Statement::new(query, b.params, vec![Kind::Text])
    }

    fn lock(&self, key: &Key) -> Statement {
        let mut b = Binds::new(self);
        let query = format!(
            "SELECT payload, CASE WHEN lease_until > {} THEN 1 ELSE 0 END,
            CASE WHEN retry_at > {} THEN 1 ELSE 0 END FROM {} WHERE {} FOR UPDATE",
            self.now,
            self.now,
            self.table,
            b.key(key)
        );
        Statement::new(query, b.params, vec![Kind::Text, Kind::I32, Kind::I32])
    }

    fn insert(&self, key: &Key, state: &State, owner: &str, lease: u64) -> Result<Statement> {
        let mut b = Binds::new(self);
        let query = format!(
            "INSERT INTO {} ({COLUMNS}) VALUES ({},{},{},{},{},0,{},{},{}+{},0,{})",
            self.table,
            b.add(&key.tenant),
            b.add(&key.workflow),
            b.add(&key.id),
            b.payload(encode(state)?),
            b.add(state.status.name()),
            b.add(state.plan.len() as i32),
            b.add(owner),
            self.now,
            b.add(lease as i64),
            self.now
        );
        Ok(Statement::new(query, b.params, vec![]))
    }

    fn update(
        &self,
        key: &Key,
        state: &State,
        owner: &str,
        lease: u64,
        claim: bool,
    ) -> Result<Statement> {
        let mut b = Binds::new(self);
        let active = state.next_step().is_some();
        let mut query = format!(
            "UPDATE {} SET payload={},phase={},steps_done={},lease_token={},
            lease_until={}+{},retry_at={}+{},updated_at={} WHERE {}",
            self.table,
            b.payload(encode(state)?),
            b.add(state.status.name()),
            b.add(state.outputs.len() as i32),
            b.add(active.then_some(owner.to_owned())),
            self.now,
            b.add(if active { lease as i64 } else { 0 }),
            self.now,
            b.add(retry_delay(state)),
            self.now,
            b.key(key)
        );
        if claim {
            query.push_str(&format!(" AND lease_until <= {}", self.now));
        } else {
            query.push_str(&format!(
                " AND lease_token={} AND lease_until > {}",
                b.add(owner),
                self.now
            ));
        }
        Ok(Statement::new(query, b.params, vec![]))
    }
}

// OCI usa bind por posição. Gere os parâmetros na ordem em que aparecem
// no SQL, inclusive quando o texto precisa de mais de um bind.
struct Binds {
    dialect: Dialect,
    params: Vec<Value>,
}

impl Binds {
    fn new(sql: &Sql) -> Self {
        Self {
            dialect: sql.dialect,
            params: vec![],
        }
    }

    fn add(&mut self, value: impl Into<Value>) -> String {
        self.params.push(value.into());
        self.dialect.placeholder(self.params.len())
    }

    fn key(&mut self, key: &Key) -> String {
        format!(
            "tenant_id={} AND workflow={} AND saga_id={}",
            self.add(&key.tenant),
            self.add(&key.workflow),
            self.add(&key.id)
        )
    }

    fn payload(&mut self, text: String) -> String {
        if self.dialect == Dialect::Postgres {
            return self.add(text);
        }
        let mut rest = text.as_str();
        let mut chunks = vec![];
        while !rest.is_empty() {
            // O bind do ORM usa VARCHAR2. Converta cada parte para CLOB
            // antes de concatenar, sem cortar um caractere UTF-8.
            let mut end = rest.len().min(4000);
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            chunks.push(format!("TO_CLOB({})", self.add(&rest[..end])));
            rest = &rest[end..];
        }
        chunks.join(" || ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn check_oci_order(stmt: &Statement) {
        let positions = stmt
            .sql
            .split(':')
            .skip(1)
            .map(|rest| {
                rest.split(|c: char| !c.is_ascii_digit())
                    .next()
                    .unwrap()
                    .parse::<usize>()
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(positions, (1..=stmt.params.len()).collect::<Vec<_>>());
    }

    #[test]
    fn oracle_uses_database_clock_and_positional_clob_chunks() {
        let sql = Sql::new(Dialect::Oracle, Some("comercio"));
        let key = Key {
            tenant: "acme".into(),
            workflow: "checkout-v1".into(),
            id: "pedido-externo".into(),
        };
        let input = json!({"valor":"ç🦜".repeat(3000)});
        let (state, _) = prepare(None, vec!["cobrar".into()], Intent::Start(input)).unwrap();
        let insert = sql.insert(&key, &state, "token", 30).unwrap();
        let claim = sql.update(&key, &state, "token", 30, true).unwrap();
        let update = sql.update(&key, &state, "token", 30, false).unwrap();
        let lock = sql.lock(&key);
        let ready = sql.ready(&key.workflow, &key.tenant, 5);
        for stmt in [&insert, &claim, &update, &lock, &ready] {
            check_oci_order(stmt);
            assert!(stmt.sql.contains("comercio.arara_sagas_v2"));
            assert!(stmt.sql.contains("SYS_EXTRACT_UTC(SYSTIMESTAMP)"));
            assert!(!stmt.sql.contains(&key.id));
        }
        assert!(sql.create_table().contains("payload CLOB NOT NULL"));
        assert!(
            sql.create_index()
                .contains("INDEX comercio.arara_sagas_due_v2")
        );
        assert!(ready.sql.ends_with("FETCH FIRST 5 ROWS ONLY"));
        assert!(lock.sql.ends_with("FOR UPDATE"));
        assert!(
            update.sql.contains("AND lease_token=:") && update.sql.contains("AND lease_until >")
        );
        assert!(claim.sql.contains("AND lease_until <="));
        let count = insert.sql.matches("TO_CLOB(").count();
        assert!(count > 4);
        let mut actual = String::new();
        for value in &insert.params[3..3 + count] {
            let Value::Text(chunk) = value else {
                panic!("esperado bind de texto")
            };
            assert!((1..=4000).contains(&chunk.len()));
            actual.push_str(chunk);
        }
        assert_eq!(encode(&state).unwrap(), actual);
        check_oci_order(&sql.catalog());
        assert_eq!(sql.catalog().params, [Value::Text("COMERCIO".into())]);
        let default_sql = Sql::new(Dialect::Oracle, None);
        assert!(default_sql.catalog().params.is_empty());
        assert!(default_sql.catalog().sql.contains("CURRENT_SCHEMA"));
    }

    #[test]
    fn postgres_release_removes_lease_and_keeps_backoff() {
        let sql = Sql::new(Dialect::Postgres, None);
        let key = Key {
            tenant: "loja".into(),
            workflow: "pedido".into(),
            id: "42".into(),
        };
        let (mut state, _) = prepare(None, vec!["pagar".into()], Intent::Start(json!({}))).unwrap();
        state.status = crate::saga::Status::Pending;
        state.attempt = 4;
        let update = sql.update(&key, &state, "anterior", 60, false).unwrap();
        assert_eq!(update.params[3], Value::Null(Kind::Text));
        assert_eq!(update.params[4], Value::I64(0));
        assert_eq!(update.params[5], Value::I64(8));
        assert_eq!(update.params.last(), Some(&Value::Text("anterior".into())));
        assert!(update.sql.contains("clock_timestamp()"));
        assert!(update.sql.contains("AND lease_token=$10 AND lease_until >"));
    }
}
