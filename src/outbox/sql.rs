//! Apenas os identificadores validados pelo ORM entram no texto do SQL.
//! O relógio da base coordena a reserva e o backoff entre as réplicas.
use super::{
    DEAD, DELIVERING, Dialect, Entry, Json, Kind, LEASE_MS, Model, PENDING, RETRYING, Receipt,
    Statement, Value, backoff,
};

pub(super) struct Sql {
    dialect: Dialect,
    table: String,
    inbox: String,
    owner: Option<String>,
    now: &'static str,
}

impl Sql {
    pub(super) fn new(dialect: Dialect, schema: Option<&str>) -> Self {
        let qualified = |name: &str| match schema {
            Some(owner) => format!("{owner}.{name}"),
            None => name.to_owned(),
        };
        Self {
            dialect,
            table: qualified(Entry::TABLE),
            inbox: qualified(Receipt::TABLE),
            owner: schema.map(str::to_owned),
            now: match dialect {
                Dialect::Postgres => "(EXTRACT(EPOCH FROM statement_timestamp()) * 1000)::bigint",
                Dialect::Oracle => {
                    "TRUNC((CAST(SYS_EXTRACT_UTC(SYSTIMESTAMP) AS DATE) - DATE '1970-01-01') * 86400000)"
                }
            },
        }
    }

    pub(super) fn index_exists(&self) -> Statement {
        match self.dialect {
            Dialect::Postgres => Statement::new(
                "SELECT COUNT(*) FROM pg_catalog.pg_index i JOIN pg_catalog.pg_class c ON i.indexrelid=c.oid \
                 WHERE i.indrelid=pg_catalog.to_regclass($1::text) AND i.indisvalid AND c.relname='arara_outbox_due'",
                vec![(&self.table).into()],
                vec![Kind::I64],
            ),
            Dialect::Oracle => {
                let (owner, params) = match &self.owner {
                    Some(name) => (":1", vec![Value::Text(name.to_ascii_uppercase())]),
                    None => ("SYS_CONTEXT('USERENV','CURRENT_SCHEMA')", vec![]),
                };
                Statement::new(
                    format!(
                        "SELECT COUNT(*) FROM sys.all_indexes WHERE table_owner={owner} \
                    AND table_name='ARARA_OUTBOX' AND index_name='ARARA_OUTBOX_DUE' AND status='VALID'"
                    ),
                    params,
                    vec![Kind::I64],
                )
            }
        }
    }

    pub(super) fn create_index(&self) -> String {
        let (index, predicate) = match (self.dialect, &self.owner) {
            (Dialect::Postgres, _) => ("arara_outbox_due".to_owned(), " WHERE due_ms IS NOT NULL"),
            (Dialect::Oracle, Some(owner)) => (format!("{owner}.arara_outbox_due"), ""),
            (Dialect::Oracle, None) => ("arara_outbox_due".to_owned(), ""),
        };
        format!("CREATE INDEX {index} ON {} (due_ms){predicate}", self.table)
    }

    fn bind(&self, i: usize) -> String {
        self.dialect.placeholder(i)
    }

    pub(super) fn insert(&self, id: String, tenant: &str, envelope: Json) -> Statement {
        Statement::new(
            format!(
                "INSERT INTO {} (id, tenant_id, envelope, state_code, attempts, due_ms, created_ms) \
             VALUES ({}, {}, {}, {PENDING}, 0, {}, {})",
                self.table,
                self.bind(1),
                self.bind(2),
                self.bind(3),
                self.now,
                self.now
            ),
            vec![id.into(), tenant.into(), Value::Json(envelope)],
            vec![],
        )
    }

    pub(super) fn receipt(&self, key: &str) -> Statement {
        Statement::new(
            format!(
                "INSERT INTO {} (id, received_ms) VALUES ({}, {})",
                self.inbox,
                self.bind(1),
                self.now
            ),
            vec![key.into()],
            vec![],
        )
    }

    fn eligible(&self) -> String {
        format!(
            "tenant_id={} AND state_code IN ({PENDING}, {RETRYING}, {DELIVERING}) AND due_ms <= {}",
            self.bind(1),
            self.now
        )
    }

    pub(super) fn candidates(&self, tenant: &str) -> Statement {
        let (columns, limit, kinds) = match self.dialect {
            Dialect::Postgres => (
                "id, envelope, attempts",
                "LIMIT 1 FOR UPDATE SKIP LOCKED",
                vec![Kind::Text, Kind::Json, Kind::I32],
            ),
            Dialect::Oracle => ("id", "FETCH FIRST 16 ROWS ONLY", vec![Kind::Text]),
        };
        Statement::new(
            format!(
                "SELECT {columns} FROM {} WHERE {} ORDER BY due_ms, id {limit}",
                self.table,
                self.eligible()
            ),
            vec![tenant.into()],
            kinds,
        )
    }

    pub(super) fn oracle_lock(&self, tenant: &str, id: &str) -> Statement {
        Statement::new(
            format!(
                "SELECT id, envelope, attempts FROM {} WHERE {} AND id=:2 FOR UPDATE SKIP LOCKED",
                self.table,
                self.eligible()
            ),
            vec![tenant.into(), id.into()],
            vec![Kind::Text, Kind::Json, Kind::I32],
        )
    }

    pub(super) fn reserve(&self, id: &str, lease: &str) -> Statement {
        Statement::new(
            format!(
                "UPDATE {} SET lease_token={}, state_code={DELIVERING}, due_ms={} + {LEASE_MS} WHERE id={}",
                self.table,
                self.bind(1),
                self.now,
                self.bind(2)
            ),
            vec![lease.into(), id.into()],
            vec![],
        )
    }

    pub(super) fn finish(&self, id: &str, lease: &str, state: i32, failures: i32) -> Statement {
        let (due, finished) = if state == RETRYING {
            (format!("{} + {}", self.now, backoff(failures)), "NULL")
        } else {
            ("NULL".to_owned(), self.now)
        };
        Statement::new(
            format!(
                "UPDATE {} SET state_code={}, attempts={}, due_ms={due}, finished_ms={finished}, lease_token=NULL \
             WHERE id={} AND lease_token={} AND state_code={DELIVERING}",
                self.table,
                self.bind(1),
                self.bind(2),
                self.bind(3),
                self.bind(4)
            ),
            vec![state.into(), failures.into(), id.into(), lease.into()],
            vec![],
        )
    }

    pub(super) fn snapshot(&self, tenant: &str) -> Statement {
        Statement::new(
            format!(
                "SELECT state_code, COUNT(*) FROM {} WHERE tenant_id={} GROUP BY state_code",
                self.table,
                self.bind(1)
            ),
            vec![tenant.into()],
            vec![Kind::I32, Kind::I64],
        )
    }

    pub(super) fn retry_dead(&self, tenant: &str) -> Statement {
        Statement::new(
            format!(
                "UPDATE {} SET attempts=0, due_ms={}, finished_ms=NULL, lease_token=NULL, state_code={PENDING} \
             WHERE tenant_id={} AND state_code={DEAD}",
                self.table,
                self.now,
                self.bind(1)
            ),
            vec![tenant.into()],
            vec![],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_both_dialects_the_scope_and_lease_are_bound() {
        for dialect in [Dialect::Postgres, Dialect::Oracle] {
            let q = Sql::new(dialect, Some("loja_a"));
            let insert = q.insert(
                "event123".into(),
                "acme",
                serde_json::json!({"data": "ação"}),
            );
            assert!(insert.sql.contains("loja_a.arara_outbox"));
            assert!(!insert.sql.contains("acme") && !insert.sql.contains("ação"));
            assert!(insert.sql.contains(&dialect.placeholder(3)));
            let finish = q.finish("event123", "token123", RETRYING, 3);
            assert!(
                finish
                    .sql
                    .contains(&format!("AND lease_token={}", dialect.placeholder(4)))
            );
            assert!(finish.sql.contains("+ 4000"));
            assert_eq!(finish.params[3], Value::from("token123"));
            assert!(q.receipt("receipt").sql.contains("loja_a.arara_inbox"));
            assert!(!q.retry_dead("acme").sql.contains("acme"));
            let done = q.finish("id", "lease", DEAD, MAX);
            assert!(done.sql.contains("due_ms=NULL"));
        }
    }

    const MAX: i32 = super::super::MAX_FAILURES;

    #[test]
    fn oracle_limits_candidates_then_locks_each_one_without_fetch_first() {
        let q = Sql::new(Dialect::Oracle, Some("loja_b"));
        let list = q.candidates("acme");
        let lock = q.oracle_lock("acme", "id");
        assert!(list.sql.ends_with("FETCH FIRST 16 ROWS ONLY"));
        assert!(!list.sql.contains("FOR UPDATE"));
        assert!(lock.sql.ends_with("AND id=:2 FOR UPDATE SKIP LOCKED"));
        assert!(lock.sql.contains(&q.eligible()));
        assert!(!lock.sql.contains("FETCH FIRST"));
        assert!(
            q.create_index()
                .starts_with("CREATE INDEX loja_b.arara_outbox_due")
        );
        assert_eq!(q.index_exists().params, [Value::from("LOJA_B")]);
        let pg = Sql::new(Dialect::Postgres, None);
        assert!(
            pg.candidates("acme")
                .sql
                .ends_with("LIMIT 1 FOR UPDATE SKIP LOCKED")
        );
        assert!(pg.create_index().ends_with("WHERE due_ms IS NOT NULL"));
    }
}
