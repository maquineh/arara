use super::{DbError, DbResult, PoolOptions, required_env};
use oracle::{
    Connection, Row, RowValue, StatementType,
    pool::{GetMode, Pool, PoolBuilder},
    sql_type::ToSql,
};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{Semaphore, oneshot},
    task::spawn_blocking,
};
use url::Url;

impl From<oracle::Error> for DbError {
    fn from(error: oracle::Error) -> Self {
        DbError::Oracle {
            oci: error.oci_code(),
            dpi: error.dpi_code(),
        }
    }
}

/// Pool OCI com concorrência limitada antes de entrar em `spawn_blocking`.
#[derive(Clone)]
pub struct Oracle {
    pool: Pool,
    permits: Arc<Semaphore>,
    options: PoolOptions,
}

/// Sessão válida dentro da closure de leitura ou transação. Não expõe o
/// controle de commit nem deixa a conexão escapar para o executor assíncrono.
pub struct OracleSession<'a>(&'a Connection);

impl OracleSession<'_> {
    /// Decodifica cada linha dentro da sessão OCI e verifica o tamanho da
    /// projeção mesmo quando a consulta não encontra registros.
    pub fn query_map<T, E>(
        &self,
        sql: &str,
        binds: &[&dyn ToSql],
        expected_columns: usize,
        mut decode: impl FnMut(&Row) -> Result<T, E>,
    ) -> Result<Vec<T>, E>
    where
        E: From<DbError>,
    {
        let rows = self.0.query(sql, binds).map_err(DbError::from)?;
        if rows.column_info().len() != expected_columns {
            return Err(DbError::Cardinality.into());
        }
        rows.map(|row| decode(&row.map_err(DbError::from)?))
            .collect()
    }

    /// Executa um INSERT de uma linha, com RETURNING id INTO :N.
    /// Informe somente os parâmetros de entrada. A saída ocupa a última
    /// posição e é recuperada no mesmo statement, sem consulta adicional.
    pub fn insert_returning_i64(&self, sql: &str, inputs: &[&dyn ToSql]) -> DbResult<i64> {
        let mut statement = self.0.statement(sql).build()?;
        let output = inputs.len() + 1;
        if statement.statement_type() != StatementType::Insert
            || !statement.is_returning()
            || statement.bind_count() != output
        {
            return Err(DbError::Config("INSERT RETURNING INTO"));
        }
        let mut binds = inputs.to_vec();
        binds.push(&None::<i64>);
        statement.execute(&binds)?;
        if statement.row_count()? != 1 {
            return Err(DbError::Cardinality);
        }
        match statement.returned_values::<_, i64>(output)?.as_slice() {
            [id] => Ok(*id),
            _ => Err(DbError::Cardinality),
        }
    }

    pub fn query<T: RowValue>(&self, sql: &str, binds: &[&dyn ToSql]) -> DbResult<Vec<T>> {
        Ok(self
            .0
            .query_as(sql, binds)?
            .collect::<oracle::Result<_>>()?)
    }

    pub fn query_opt<T: RowValue>(&self, sql: &str, binds: &[&dyn ToSql]) -> DbResult<Option<T>> {
        let mut rows = self.0.query_as(sql, binds)?;
        let first = rows.next().transpose()?;
        if rows.next().transpose()?.is_some() {
            return Err(DbError::Cardinality);
        }
        Ok(first)
    }

    pub fn query_one<T: RowValue>(&self, sql: &str, binds: &[&dyn ToSql]) -> DbResult<T> {
        self.query_opt(sql, binds)?.ok_or(DbError::Cardinality)
    }

    pub fn execute(&self, sql: &str, binds: &[&dyn ToSql]) -> DbResult<u64> {
        Ok(self.0.execute(sql, binds)?.row_count()?)
    }

    pub fn execute_named(&self, sql: &str, binds: &[(&str, &dyn ToSql)]) -> DbResult<u64> {
        Ok(self.0.execute_named(sql, binds)?.row_count()?)
    }
}

// Formato deliberadamente restrito ao Easy Connect Plus de um único serviço.
// A aplicação não recebe parâmetros arbitrários de transporte na DSN.
fn easy_connect(dsn: &str, wait: Duration) -> DbResult<String> {
    const INVALID: DbError = DbError::Config("ARARA_ORACLE_DSN");
    let url = Url::parse(dsn).map_err(|_| INVALID)?;
    let host = url.host_str().ok_or(INVALID)?;
    let port = url.port().filter(|port| *port != 0).ok_or(INVALID)?;
    let service = url.path().strip_prefix('/').ok_or(INVALID)?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || service.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        || !service
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_$#".contains(&b))
    {
        return Err(INVALID);
    }
    let tls = match url.scheme() {
        "tcps" => "&ssl_server_dn_match=on",
        "tcp" if host == "127.0.0.1" => "",
        _ => return Err(INVALID),
    };
    let seconds = wait.as_millis().div_ceil(1000);
    Ok(format!(
        "{}://{host}:{port}/{service}?connect_timeout={seconds}&transport_connect_timeout={seconds}&retry_count=0{tls}",
        url.scheme()
    ))
}

impl Oracle {
    pub async fn from_env() -> DbResult<Self> {
        Self::connect(
            &required_env("ARARA_ORACLE_USER")?,
            &required_env("ARARA_ORACLE_PASSWORD")?,
            &required_env("ARARA_ORACLE_DSN")?,
            PoolOptions::from_env("ARARA_ORACLE")?,
        )
        .await
    }

    pub async fn connect(
        user: &str,
        password: &str,
        dsn: &str,
        options: PoolOptions,
    ) -> DbResult<Self> {
        let options = options.validate()?;
        if user.trim().is_empty() || password.is_empty() {
            return Err(DbError::Config("credenciais Oracle"));
        }
        let dsn = easy_connect(dsn, options.wait_timeout)?;
        let user = user.to_owned();
        let password = password.to_owned();
        let pool = spawn_blocking(move || {
            PoolBuilder::new(user, password, dsn)
                .min_connections(1)
                .max_connections(options.max_connections)
                .connection_increment(1)
                .get_mode(GetMode::NoWait)
                .ping_timeout(options.wait_timeout)?
                .build()
        })
        .await
        .map_err(|_| DbError::Worker)??;
        let db = Self {
            pool,
            permits: Arc::new(Semaphore::new(options.max_connections as usize)),
            options,
        };
        db.ping().await?;
        Ok(db)
    }

    pub async fn ping(&self) -> DbResult<()> {
        self.read(|c| c.query_one::<i32>("SELECT 1 FROM DUAL", &[]))
            .await?;
        Ok(())
    }

    /// Abre uma transação de leitura e a encerra com rollback.
    pub async fn read<T, F>(&self, work: F) -> DbResult<T>
    where
        F: FnOnce(&OracleSession<'_>) -> DbResult<T> + Send + 'static,
        T: Send + 'static,
    {
        self.run(false, work).await
    }

    /// A closure síncrona é executada fora das threads assíncronas do Tokio.
    /// Retorne `Ok` para confirmar ou `Err` para desfazer o DML.
    pub async fn transaction<T, F>(&self, work: F) -> DbResult<T>
    where
        F: FnOnce(&OracleSession<'_>) -> DbResult<T> + Send + 'static,
        T: Send + 'static,
    {
        self.run(true, work).await
    }

    async fn run<T, F>(&self, write: bool, work: F) -> DbResult<T>
    where
        F: FnOnce(&OracleSession<'_>) -> DbResult<T> + Send + 'static,
        T: Send + 'static,
    {
        let permit = tokio::time::timeout(
            self.options.wait_timeout,
            self.permits.clone().acquire_owned(),
        )
        .await
        .map_err(|_| DbError::PoolTimeout)?
        .map_err(|_| DbError::PoolUnavailable)?;
        let pool = self.pool.clone();
        let timeout = self.options.query_timeout;
        // Se a requisição HTTP for cancelada, o receptor é descartado. Uma
        // chamada OCI em execução pode terminar, mas evitamos iniciar um
        // commit depois de observar o cancelamento.
        let (pending, _request) = oneshot::channel::<()>();
        spawn_blocking(move || {
            let _permit = permit;
            if pending.is_closed() {
                return Err(DbError::Aborted);
            }
            let mut conn = pool.get()?;
            conn.set_autocommit(false);
            conn.set_call_timeout(Some(timeout))?;
            if !write {
                conn.execute("SET TRANSACTION READ ONLY", &[])?;
            }
            let result = if pending.is_closed() {
                Err(DbError::Aborted)
            } else {
                work(&OracleSession(&conn))
            };
            match result {
                Ok(value) if write && !pending.is_closed() => {
                    conn.commit()?;
                    Ok(value)
                }
                Ok(value) => {
                    conn.rollback()?;
                    if write {
                        Err(DbError::Aborted)
                    } else {
                        Ok(value)
                    }
                }
                Err(error) => Err(error.after_rollback(conn.rollback().map_err(Into::into))),
            }
        })
        .await
        .map_err(|_| DbError::Worker)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easy_connect_limits_transport_options_and_requires_tls() {
        let timeout = Duration::from_millis(1500);
        let dsn = easy_connect("tcps://ora.example:2484/service.test", timeout).unwrap();
        assert!(dsn.contains("ssl_server_dn_match=on"));
        assert!(dsn.contains("connect_timeout=2"));
        assert!(easy_connect("tcp://127.0.0.1:1521/DEVPDB", timeout).is_ok());
        for raw in [
            "tcp://ora.example:1521/SERVICE",
            "tcps://ora.example:2484/SERVICE?ssl_server_dn_match=off",
            "tcps://user:secret@ora.example:2484/SERVICE",
            "tcps://ora.example:2484/",
            "tcps://ora.example:2484/path/other",
            "tcps://ora.example:2484/a%3fb",
        ] {
            assert_eq!(
                easy_connect(raw, timeout),
                Err(DbError::Config("ARARA_ORACLE_DSN"))
            );
        }
    }
}
