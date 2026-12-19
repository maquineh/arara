//! Identidades locais. O vínculo é a operação atômica do repositório.
use super::random_token;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum StoreError {
    #[error("identidade ou provedor já vinculado a outra conta")]
    Conflict,
    #[error("repositório de identidades indisponível")]
    Unavailable,
}

/// Os backends recebem só o emissor e o HMAC do sujeito, nunca o ID token ou o CPF.
#[async_trait::async_trait]
pub trait IdentityStore: Send + Sync {
    /// Sem link: busca ou cria uma conta. Com link: exige conta existente.
    /// O par emissor/sujeito e o par conta/emissor são únicos.
    async fn resolve(
        &self,
        issuer: &str,
        subject_key: &str,
        link_to: Option<&str>,
    ) -> Result<String, StoreError>;
    async fn issuers(&self, user_id: &str) -> Result<Vec<String>, StoreError>;
}

/// SQLite local com operação bloqueante isolada do executor assíncrono.
#[derive(Clone)]
pub struct SqliteStore(Arc<Mutex<Connection>>);

impl SqliteStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let db = Connection::open(path).map_err(|_| StoreError::Unavailable)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS arara_identities (
                issuer TEXT NOT NULL, subject_key TEXT NOT NULL, user_id TEXT NOT NULL,
                PRIMARY KEY(issuer, subject_key), UNIQUE(user_id, issuer)
            );",
        )
        .map_err(|_| StoreError::Unavailable)?;
        Ok(Self(Arc::new(Mutex::new(db))))
    }

    pub fn memory() -> Result<Self, StoreError> {
        Self::open(":memory:")
    }

    async fn run<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, StoreError> {
        let conn = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut db = conn.lock().map_err(|_| StoreError::Unavailable)?;
            op(&mut db).map_err(|_| StoreError::Unavailable)
        })
        .await
        .map_err(|_| StoreError::Unavailable)?
    }
}

#[async_trait::async_trait]
impl IdentityStore for SqliteStore {
    async fn resolve(
        &self,
        issuer: &str,
        subject_key: &str,
        link_to: Option<&str>,
    ) -> Result<String, StoreError> {
        let (iss, sub, link) = (
            issuer.to_owned(),
            subject_key.to_owned(),
            link_to.map(str::to_owned),
        );
        self.run(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let existing: Option<String> = tx.query_row(
                "SELECT user_id FROM arara_identities WHERE issuer=? AND subject_key=?",
                params![iss, sub], |row| row.get(0)
            ).optional()?;
            if let Some(user) = existing {
                return Ok((link.as_ref().is_none_or(|id| id == &user)).then_some(user));
            }
            if let Some(id) = link.as_ref() {
                let allowed: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM arara_identities WHERE user_id=?1)
                     AND NOT EXISTS (SELECT 1 FROM arara_identities WHERE user_id=?1 AND issuer=?2)",
                    params![id, iss], |row| row.get(0))?;
                if !allowed { return Ok(None); }
            }
            let user = link.unwrap_or_else(random_token);
            tx.execute("INSERT INTO arara_identities (issuer,subject_key,user_id) VALUES (?,?,?)", params![iss,sub,user])?;
            tx.commit()?;
            Ok(Some(user))
        }).await?.ok_or(StoreError::Conflict)
    }

    async fn issuers(&self, user_id: &str) -> Result<Vec<String>, StoreError> {
        let id = user_id.to_owned();
        self.run(move |db| {
            let mut stmt =
                db.prepare("SELECT issuer FROM arara_identities WHERE user_id=? ORDER BY issuer")?;
            stmt.query_map([id], |row| row.get(0))?.collect()
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn atomic_link() {
        let db = SqliteStore::memory().unwrap();
        let a = db.resolve("A", "alice", None).await.unwrap();
        let b = db.resolve("A", "bob", None).await.unwrap();
        assert_ne!(a, b);
        let (x, y) = tokio::join!(
            db.resolve("B", "subject", Some(&a)),
            db.resolve("B", "subject", Some(&b))
        );
        assert_ne!(x.is_ok(), y.is_ok());
        let winner = x.or(y).unwrap();
        assert_eq!(db.resolve("B", "subject", None).await.unwrap(), winner);
        assert_eq!(
            db.resolve("B", "other", Some(&winner)).await,
            Err(StoreError::Conflict)
        );
        assert_eq!(
            db.resolve("C", "other", Some("missing")).await,
            Err(StoreError::Conflict)
        );
        assert_eq!(db.issuers(&winner).await.unwrap(), ["A", "B"]);
    }
}
