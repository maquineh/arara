//! Migrations explícitas. Cada item dos scripts contém um comando completo.
//! O histórico e os scripts mudam juntos no PostgreSQL. No Oracle, a intenção
//! é confirmada antes do DDL e uma execução interrompida exige reconciliação.

use crate::{Database, Dialect, Error, Executor, Kind, Result, Statement, Transaction, Value};
use sha2::{Digest, Sha256};

/// Uma versão imutável do esquema, com scripts escolhidos para o dialeto ativo.
#[derive(Clone, Copy, Debug)]
pub struct Migration<'a> {
    pub version: i64,
    pub name: &'a str,
    pub up: &'a [&'a str],
    pub down: &'a [&'a str],
}

impl<'a> Migration<'a> {
    pub const fn new(version: i64, name: &'a str, up: &'a [&'a str], down: &'a [&'a str]) -> Self {
        Self {
            version,
            name,
            up,
            down,
        }
    }

    /// O tamanho prefixado de cada item distingue comandos com fronteiras diferentes.
    pub fn checksum(&self) -> String {
        let mut h = Sha256::new();
        h.update(b"arara-migration-v1");
        h.update(self.version.to_be_bytes());
        h.update((self.name.len() as u64).to_be_bytes());
        h.update(self.name);
        for script in [self.up, self.down] {
            h.update((script.len() as u64).to_be_bytes());
            for sql in script {
                h.update((sql.len() as u64).to_be_bytes());
                h.update(sql);
            }
        }
        format!("{:x}", h.finalize())
    }
}

/// DirtyUp e DirtyDown indicam DDL em andamento ou interrompido no Oracle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    Applied,
    DirtyUp,
    DirtyDown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub version: i64,
    pub name: String,
    pub checksum: String,
    pub state: State,
}

/// Plano em ordem crescente. Use um histórico distinto por aplicação no mesmo esquema.
pub struct Migrator<'a> {
    plan: &'a [Migration<'a>],
    history: String,
}

#[derive(Copy, Clone)]
enum Direction {
    Up,
    Down(usize),
}

impl<'a> Migrator<'a> {
    pub fn new(plan: &'a [Migration<'a>]) -> Result<Self> {
        let mut last = 0;
        for m in plan {
            if m.version <= last {
                return Err(Error::Invalid(
                    "versões devem ser positivas e estritamente crescentes",
                ));
            }
            if m.name.trim().is_empty() || m.name.len() > 200 || m.name.contains('\0') {
                return Err(Error::Invalid("nome de migration inválido"));
            }
            if m.up.is_empty()
                || m.down.is_empty()
                || m.up.iter().chain(m.down).any(|s| !script_command(s))
            {
                return Err(Error::Invalid(
                    "cada migration deve conter comandos up e down válidos",
                ));
            }
            last = m.version;
        }
        Ok(Self {
            plan,
            history: "arara_schema_migrations".into(),
        })
    }

    /// Nome SQL simples sem aspas, sem qualificador de esquema e com até 30 bytes.
    pub fn with_history(mut self, name: &str) -> Result<Self> {
        if !(1..=30).contains(&name.len())
            || !name.as_bytes()[0].is_ascii_alphabetic()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(Error::Invalid("identificador de histórico inválido"));
        }
        self.history = name.to_owned();
        Ok(self)
    }

    /// Inicializa o histórico se necessário e confere os scripts já instalados.
    pub async fn status(&self, db: &Database) -> Result<Vec<Status>> {
        let (tx, status) = self.inspect(db, true).await?;
        tx.commit().await?;
        Ok(status)
    }

    /// Executa as versões pendentes. Retorna as versões aplicadas, em ordem.
    pub async fn up(&self, db: &Database) -> Result<Vec<i64>> {
        self.apply(db, Direction::Up).await
    }

    /// Desfaz exatamente os últimos `steps` passos em ordem inversa.
    pub async fn down(&self, db: &Database, steps: usize) -> Result<Vec<i64>> {
        if steps == 0 {
            return Err(Error::Invalid("a quantidade de passos deve ser positiva"));
        }
        self.apply(db, Direction::Down(steps)).await
    }

    fn create_history(&self, dialect: Dialect) -> String {
        let table = &self.history;
        match dialect {
            Dialect::Postgres => format!(
                "CREATE TABLE IF NOT EXISTS {table} (\
                  version_id BIGINT PRIMARY KEY, name VARCHAR(200) NOT NULL, \
                  digest VARCHAR(64) NOT NULL, phase VARCHAR(12) NOT NULL, \
                  changed_at TIMESTAMPTZ DEFAULT CURRENT_TIMESTAMP NOT NULL)"
            ),
            // O PL/SQL ignora apenas objeto já existente. A consulta posterior
            // também valida se a tabela possui todas as colunas necessárias.
            Dialect::Oracle => format!(
                "BEGIN EXECUTE IMMEDIATE 'CREATE TABLE {table} (\
                 version_id NUMBER(19) PRIMARY KEY, name VARCHAR2(200 BYTE) NOT NULL, \
                 digest VARCHAR2(64 BYTE) NOT NULL, phase VARCHAR2(12 BYTE) NOT NULL, \
                 changed_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP NOT NULL)'; \
                 EXCEPTION WHEN OTHERS THEN IF SQLCODE <> -955 THEN RAISE; END IF; END;"
            ),
        }
    }

    // PostgreSQL protege também a primeira criação do histórico. O lock dura
    // somente até o término do lote. Oracle protege a decisão e a reserva.
    async fn inspect(&self, db: &Database, bootstrap: bool) -> Result<(Transaction, Vec<Status>)> {
        let tx = db.begin().await?;
        let table = &self.history;
        if matches!(db.dialect(), Dialect::Postgres) {
            tx.run(Statement {
                sql: "SELECT 1::bigint FROM pg_catalog.pg_advisory_xact_lock(619974520125::bigint)"
                    .into(),
                params: vec![],
                columns: vec![Kind::I64],
                returning: false,
            })
            .await?;
        }
        if bootstrap {
            tx.run(command(self.create_history(db.dialect()))).await?;
        }
        if matches!(db.dialect(), Dialect::Oracle) {
            tx.run(command(format!(
                "LOCK TABLE {table} IN EXCLUSIVE MODE WAIT 5"
            )))
            .await?;
        }
        let rows = tx
            .run(Statement {
                sql: format!(
                    "SELECT version_id, name, digest, phase FROM {table} ORDER BY version_id"
                ),
                params: vec![],
                columns: vec![Kind::I64, Kind::Text, Kind::Text, Kind::Text],
                returning: false,
            })
            .await?
            .rows;
        let status = self.check(&rows)?;
        Ok((tx, status))
    }

    fn check(&self, rows: &[Vec<Value>]) -> Result<Vec<Status>> {
        if rows.len() > self.plan.len() {
            return Err(Error::Migration(
                "há versões instaladas ausentes do plano".into(),
            ));
        }
        self.plan
            .iter()
            .enumerate()
            .map(|(index, m)| {
                let digest = m.checksum();
                let state = match rows.get(index).map(Vec::as_slice) {
                    None => State::Pending,
                    Some(
                        [
                            Value::I64(v),
                            Value::Text(name),
                            Value::Text(sum),
                            Value::Text(phase),
                        ],
                    ) => {
                        if *v != m.version || name != m.name || sum != &digest {
                            return Err(Error::Migration(format!(
                                "histórico divergente na versão {v}, esperada {}",
                                m.version
                            )));
                        }
                        match phase.as_str() {
                            "applied" => State::Applied,
                            "dirty_up" if index + 1 == rows.len() => State::DirtyUp,
                            "dirty_down" if index + 1 == rows.len() => State::DirtyDown,
                            _ => {
                                return Err(Error::Migration(format!(
                                    "estado inválido na versão {v}"
                                )));
                            }
                        }
                    }
                    Some(_) => return Err(Error::Decode),
                };
                Ok(Status {
                    version: m.version,
                    name: m.name.into(),
                    checksum: digest,
                    state,
                })
            })
            .collect()
    }

    async fn apply(&self, db: &Database, direction: Direction) -> Result<Vec<i64>> {
        let (mut tx, status) = self.inspect(db, true).await?;
        let applied = clean_count(&status)?;
        let pending: Vec<_> = match direction {
            Direction::Up => self.plan[applied..].iter().collect(),
            Direction::Down(steps) if steps <= applied => {
                self.plan[applied - steps..applied].iter().rev().collect()
            }
            Direction::Down(_) => {
                return Err(Error::Invalid(
                    "passos excedem a quantidade de migrations aplicadas",
                ));
            }
        };
        let oracle = matches!(db.dialect(), Dialect::Oracle);
        let mut changed = Vec::with_capacity(pending.len());
        for (index, m) in pending.iter().enumerate() {
            if oracle {
                if index > 0 {
                    // O passo anterior já foi confirmado. Releia o histórico sob
                    // novo lock para detectar uma execução concorrente entre versões.
                    tx.commit().await?;
                    let (next, fresh) = self.inspect(db, false).await?;
                    let expected = match direction {
                        Direction::Up => applied + index,
                        Direction::Down(_) => applied - index,
                    };
                    if clean_count(&fresh)? != expected {
                        return Err(Error::Migration(
                            "histórico alterado por outra execução".into(),
                        ));
                    }
                    tx = next;
                }
                self.journal(&tx, m, direction, true).await?;
                tx.commit().await?;
                tx = db.begin().await?;
            }
            let script = match direction {
                Direction::Up => m.up,
                Direction::Down(_) => m.down,
            };
            for (i, sql) in script.iter().enumerate() {
                tx.run(command((*sql).into())).await.map_err(|err| {
                    Error::Migration(format!(
                        "versão {}, comando {} falhou ({err})",
                        m.version,
                        i + 1
                    ))
                })?;
            }
            self.journal(&tx, m, direction, false).await?;
            changed.push(m.version);
        }
        tx.commit().await?;
        Ok(changed)
    }

    async fn journal(
        &self,
        tx: &Transaction,
        m: &Migration<'_>,
        direction: Direction,
        reserve: bool,
    ) -> Result<()> {
        let statement = self.journal_statement(tx.dialect(), m, direction, reserve);
        if tx.run(statement).await?.affected != 1 {
            return Err(Error::Migration(format!(
                "reserva inconsistente na versão {}",
                m.version
            )));
        }
        Ok(())
    }

    fn journal_statement(
        &self,
        dialect: Dialect,
        m: &Migration<'_>,
        direction: Direction,
        reserve: bool,
    ) -> Statement {
        let table = &self.history;
        let mut params = vec![Value::I64(m.version), Value::Text(m.checksum())];
        let template = match (direction, reserve, dialect) {
            (Direction::Up, false, Dialect::Oracle) => format!(
                "UPDATE {table} SET phase='applied', changed_at=CURRENT_TIMESTAMP \
                 WHERE version_id=$1 AND digest=$2 AND phase='dirty_up'"
            ),
            (Direction::Up, _, _) => {
                params.push(Value::Text(m.name.to_owned()));
                let phase = if reserve { "dirty_up" } else { "applied" };
                format!(
                    "INSERT INTO {table} (version_id,digest,name,phase) VALUES ($1,$2,$3,'{phase}')"
                )
            }
            (Direction::Down(_), true, _) => format!(
                "UPDATE {table} SET phase='dirty_down', changed_at=CURRENT_TIMESTAMP \
                 WHERE version_id=$1 AND digest=$2 AND phase='applied'"
            ),
            (Direction::Down(_), false, _) => {
                let phase = if matches!(dialect, Dialect::Oracle) {
                    "dirty_down"
                } else {
                    "applied"
                };
                format!("DELETE FROM {table} WHERE version_id=$1 AND digest=$2 AND phase='{phase}'")
            }
        };
        // Somente os templates internos têm seus marcadores adaptados.
        let sql = match dialect {
            Dialect::Oracle => template.replace('$', ":"),
            Dialect::Postgres => template,
        };
        Statement::new(sql, params, vec![])
    }
}

fn clean_count(status: &[Status]) -> Result<usize> {
    if let Some(s) = status
        .iter()
        .find(|s| matches!(s.state, State::DirtyUp | State::DirtyDown))
    {
        return Err(Error::Migration(format!(
            "versão {} em andamento ou interrompida ({:?}), confira o histórico",
            s.version, s.state
        )));
    }
    Ok(status.iter().filter(|s| s.state == State::Applied).count())
}

fn command(sql: String) -> Statement {
    Statement::new(sql, vec![], vec![])
}

// Evite commits acidentais de scripts SQL exportados por ferramentas.
// Este controle de conveniência não é um analisador SQL nem uma sandbox.
// O operador fornece somente scripts revisados de fonte confiável.
fn script_command(mut sql: &str) -> bool {
    if sql.contains('\0') {
        return false;
    }
    loop {
        sql = sql.trim_start();
        if let Some(comment) = sql.strip_prefix("--") {
            let Some((_, rest)) = comment.split_once('\n') else {
                return false;
            };
            sql = rest;
        } else if let Some(comment) = sql.strip_prefix("/*") {
            let Some((_, rest)) = comment.split_once("*/") else {
                return false;
            };
            sql = rest;
        } else {
            break;
        }
    }
    let first = sql
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or_default();
    !matches!(
        first.to_ascii_uppercase().as_str(),
        "" | "ABORT"
            | "COMMIT"
            | "END"
            | "ROLLBACK"
            | "START"
            | "PREPARE"
            | "SAVEPOINT"
            | "RELEASE"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: Migration<'static> = Migration::new(
        1,
        "itens",
        &["CREATE TABLE itens (id INTEGER)"],
        &["DROP TABLE itens"],
    );
    const NEXT: Migration<'static> = Migration::new(
        2,
        "dados",
        &["INSERT INTO itens VALUES (1)"],
        &["DELETE FROM itens WHERE id=1"],
    );

    fn entry(m: Migration<'_>, phase: &str) -> Vec<Value> {
        vec![
            Value::I64(m.version),
            Value::Text(m.name.into()),
            Value::Text(m.checksum()),
            Value::Text(phase.into()),
        ]
    }

    #[test]
    fn require_known_contiguous_history() {
        let m = Migrator::new(&[BASE, NEXT]).unwrap();
        assert_eq!(
            m.check(&[entry(BASE, "applied")]).unwrap()[1].state,
            State::Pending
        );
        assert!(m.check(&[entry(NEXT, "applied")]).is_err());
        assert!(
            m.check(&[entry(BASE, "applied"), entry(NEXT, "unknown")])
                .is_err()
        );
        assert!(
            m.check(&[entry(BASE, "dirty_up"), entry(NEXT, "applied")])
                .is_err()
        );
        assert!(
            m.check(&[entry(
                Migration {
                    down: &["DROP TABLE other"],
                    ..BASE
                },
                "applied"
            )])
            .is_err()
        );
        assert!(
            m.check(&[
                entry(BASE, "applied"),
                entry(NEXT, "applied"),
                entry(NEXT, "applied")
            ])
            .is_err()
        );
    }

    #[test]
    fn oracle_interruption_stops_both_directions() {
        let m = Migrator::new(&[BASE, NEXT]).unwrap();
        for (phase, state) in [
            ("dirty_up", State::DirtyUp),
            ("dirty_down", State::DirtyDown),
        ] {
            let status = m
                .check(&[entry(BASE, "applied"), entry(NEXT, phase)])
                .unwrap();
            assert_eq!(status[1].state, state);
            assert!(clean_count(&status).is_err());
        }
    }

    #[test]
    fn oracle_reserve_then_confirm() {
        let m = Migrator::new(&[BASE])
            .unwrap()
            .with_history("app_migrations")
            .unwrap();
        let ddl = m.create_history(Dialect::Oracle);
        assert!(ddl.contains("CREATE TABLE app_migrations") && ddl.contains("-955"));
        let make = |dir, reserve| m.journal_statement(Dialect::Oracle, &BASE, dir, reserve);
        let insert = make(Direction::Up, true);
        assert!(insert.sql.contains("VALUES (:1,:2,:3,'dirty_up')"));
        assert_eq!(insert.params.len(), 3);
        let finish = make(Direction::Up, false);
        assert!(
            finish.sql.contains("SET phase='applied'") && finish.sql.contains("phase='dirty_up'")
        );
        let prepare = make(Direction::Down(1), true);
        assert!(
            prepare.sql.contains("SET phase='dirty_down'")
                && prepare.sql.contains("phase='applied'")
        );
        let remove = make(Direction::Down(1), false);
        assert!(
            remove.sql.contains("DELETE FROM app_migrations")
                && remove.sql.contains("phase='dirty_down'")
        );
    }
}
