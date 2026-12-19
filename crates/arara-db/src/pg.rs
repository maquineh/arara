use super::{DbError, DbResult, PoolOptions, required_env};
use deadpool_postgres::{Client, Manager, ManagerConfig, Pool, PoolError, RecyclingMethod};
use native_tls::{Certificate, TlsConnector};
use postgres_native_tls::MakeTlsConnector;
use std::{env, net::IpAddr, time::Duration};
use tokio_postgres::{
    Config, NoTls,
    config::{Host, SslMode},
    types::ToSql,
};

pub use deadpool_postgres::Transaction as PgTransaction;
pub use tokio_postgres::Row as PgRow;

impl From<tokio_postgres::Error> for DbError {
    fn from(error: tokio_postgres::Error) -> Self {
        DbError::Postgres {
            sqlstate: error.code().map(|v| v.code().to_owned()),
        }
    }
}

/// Pool compartilhado entre tarefas. Clonar o provider não cria conexões.
#[derive(Clone)]
pub struct Postgres {
    pool: Pool,
    wait_timeout: Duration,
}

fn config(url: &str, limits: PoolOptions) -> DbResult<Config> {
    let bad = DbError::Config("ARARA_POSTGRES_URL");
    let mut cfg = url
        .parse::<Config>()
        .map_err(|_| DbError::Config("ARARA_POSTGRES_URL"))?;
    // hostaddr pode substituir o endereço resolvido de 'host'.
    if cfg.get_hosts().is_empty() || !cfg.get_hostaddrs().is_empty() {
        return Err(bad);
    }
    if cfg.get_ssl_mode() == SslMode::Disable {
        for host in cfg.get_hosts() {
            match host {
                Host::Tcp(name) if name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()) => {}
                #[cfg(unix)]
                Host::Unix(_) => {}
                _ => return Err(bad),
            }
        }
    } else {
        // O padrão 'prefer' do driver aceitaria um servidor sem TLS.
        cfg.ssl_mode(SslMode::Require);
    }
    let timeout = limits.query_timeout.as_millis();
    let opts = format!(
        "{} -c statement_timeout={timeout} -c idle_in_transaction_session_timeout={timeout}",
        cfg.get_options().unwrap_or_default()
    );
    cfg.options(&opts)
        .connect_timeout(limits.wait_timeout)
        .tcp_user_timeout(limits.query_timeout);
    Ok(cfg)
}

impl Postgres {
    /// Usa ARARA_POSTGRES_URL e, opcionalmente, ARARA_POSTGRES_CA (arquivo PEM).
    pub async fn from_env() -> DbResult<Self> {
        let pem = match env::var_os("ARARA_POSTGRES_CA") {
            Some(path) => Some(
                tokio::task::spawn_blocking(move || std::fs::read(path))
                    .await
                    .map_err(|_| DbError::Worker)?
                    .map_err(|_| DbError::Config("ARARA_POSTGRES_CA"))?,
            ),
            None => None,
        };
        Self::connect_with_ca(
            &required_env("ARARA_POSTGRES_URL")?,
            PoolOptions::from_env("ARARA_POSTGRES")?,
            pem.as_deref(),
        )
        .await
    }

    pub async fn connect(url: &str, limits: PoolOptions) -> DbResult<Self> {
        Self::connect_with_ca(url, limits, None).await
    }

    /// Adiciona uma autoridade certificadora PEM às raízes do sistema.
    pub async fn connect_with_ca(
        url: &str,
        limits: PoolOptions,
        ca_pem: Option<&[u8]>,
    ) -> DbResult<Self> {
        let limits = limits.validate()?;
        let config = config(url, limits)?;
        let manager = ManagerConfig {
            recycling_method: RecyclingMethod::Clean,
        };
        let manager = if config.get_ssl_mode() == SslMode::Disable {
            if ca_pem.is_some() {
                return Err(DbError::Config("sslmode=disable com CA"));
            }
            Manager::from_config(config, NoTls, manager)
        } else {
            let mut tls = TlsConnector::builder();
            if let Some(pem) = ca_pem {
                tls.add_root_certificate(
                    Certificate::from_pem(pem).map_err(|_| DbError::Config("ARARA_POSTGRES_CA"))?,
                );
            }
            let tls = tls.build().map_err(|_| DbError::Config("TLS"))?;
            Manager::from_config(config, MakeTlsConnector::new(tls), manager)
        };
        let pool = Pool::builder(manager)
            .max_size(limits.max_connections as usize)
            .build()
            .map_err(|_| DbError::PoolUnavailable)?;
        let db = Self {
            pool,
            wait_timeout: limits.wait_timeout,
        };
        db.ping().await?;
        Ok(db)
    }

    async fn get(&self) -> DbResult<Client> {
        tokio::time::timeout(self.wait_timeout, self.pool.get())
            .await
            .map_err(|_| DbError::PoolTimeout)?
            .map_err(|err| match err {
                PoolError::Backend(err) => err.into(),
                _ => DbError::PoolUnavailable,
            })
    }

    pub async fn ping(&self) -> DbResult<()> {
        self.query_one("SELECT 1", &[]).await?;
        Ok(())
    }

    pub async fn query_one(&self, sql: &str, binds: &[&(dyn ToSql + Sync)]) -> DbResult<PgRow> {
        Ok(self.get().await?.query_one(sql, binds).await?)
    }

    pub async fn query_opt(
        &self,
        sql: &str,
        binds: &[&(dyn ToSql + Sync)],
    ) -> DbResult<Option<PgRow>> {
        Ok(self.get().await?.query_opt(sql, binds).await?)
    }

    pub async fn query(&self, sql: &str, binds: &[&(dyn ToSql + Sync)]) -> DbResult<Vec<PgRow>> {
        Ok(self.get().await?.query(sql, binds).await?)
    }

    pub async fn execute(&self, sql: &str, binds: &[&(dyn ToSql + Sync)]) -> DbResult<u64> {
        Ok(self.get().await?.execute(sql, binds).await?)
    }

    /// A closure executa comandos na mesma conexão. Propague os erros com `?`.
    /// Ao retornar `Err`, a transação é desfeita e o erro é devolvido ao chamador.
    pub async fn transaction<T>(
        &self,
        work: impl AsyncFnOnce(&PgTransaction<'_>) -> DbResult<T>,
    ) -> DbResult<T> {
        let mut client = self.get().await?;
        let tx = client.transaction().await?;
        match work(&tx).await {
            Ok(value) => {
                tx.commit().await?;
                Ok(value)
            }
            Err(error) => Err(error.after_rollback(tx.rollback().await.map_err(Into::into))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_upgrades_prefer_and_blocks_remote_plaintext() {
        let opts = PoolOptions::default();
        let cfg = config("postgresql://db.example/db", opts).unwrap();
        assert_eq!(cfg.get_ssl_mode(), SslMode::Require);
        assert!(
            cfg.get_options()
                .unwrap()
                .contains("statement_timeout=15000")
        );
        for url in [
            "postgresql://db.example/db?sslmode=disable",
            "host=127.0.0.1,db.example sslmode=disable",
            "host=127.0.0.1 hostaddr=10.0.0.1 sslmode=disable",
            "password=secret sslmode=disable",
        ] {
            let err = config(url, opts).unwrap_err();
            assert_eq!(err, DbError::Config("ARARA_POSTGRES_URL"));
            assert!(!format!("{err:?}").contains("secret"));
        }
        assert!(config("postgresql://127.0.0.1/db?sslmode=disable", opts).is_ok());
    }
}
