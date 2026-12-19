//! Persistência opcional de vínculos. O esquema é aplicado fora do servidor.
//! As duas restrições de unicidade são parte do protocolo de concorrência.
//! Nenhuma operação de login ou vínculo atualiza o dono de outra identidade.

use super::{IdentityStore, StoreError, random_token};

fn check_owner(owner: Option<String>, link_to: Option<&str>) -> Result<String, StoreError> {
    match owner {
        Some(id) if link_to.is_none_or(|target| id == target) => Ok(id),
        _ => Err(StoreError::Conflict),
    }
}

#[cfg(feature = "postgres")]
#[async_trait::async_trait]
impl IdentityStore for crate::db::Postgres {
    async fn resolve(
        &self,
        issuer: &str,
        subject_key: &str,
        link_to: Option<&str>,
    ) -> Result<String, StoreError> {
        const OWNER: &str =
            "SELECT user_id FROM arara_identities WHERE issuer = $1 AND subject_key = $2";
        // Uma única instrução grava o vínculo, condicionada à existência da conta
        // quando se trata de vinculação. Só o primeiro login pode criar uma conta.
        const INSERT: &str = "
            INSERT INTO arara_identities (issuer, subject_key, user_id)
            SELECT $1, $2, $3::text
            WHERE $4 OR EXISTS (SELECT 1 FROM arara_identities WHERE user_id = $3)
            ON CONFLICT DO NOTHING";
        let lookup = async || {
            self.query_opt(OWNER, &[&issuer, &subject_key])
                .await
                .map_err(|_| StoreError::Unavailable)?
                .map(|row| row.try_get::<_, String>(0))
                .transpose()
                .map_err(|_| StoreError::Unavailable)
        };
        if let Some(owner) = lookup().await? {
            return check_owner(Some(owner), link_to);
        }

        let candidate = link_to.map_or_else(random_token, str::to_owned);
        let created = self
            .execute(
                INSERT,
                &[&issuer, &subject_key, &candidate, &link_to.is_none()],
            )
            .await
            .map_err(|_| StoreError::Unavailable)?;
        if created == 1 {
            return Ok(candidate);
        }

        // Uma inserção concorrente pode ter sido invisível ao snapshot do INSERT.
        // Outra instrução enxerga o vencedor já confirmado pelo banco.
        check_owner(lookup().await?, link_to)
    }

    async fn issuers(&self, user_id: &str) -> Result<Vec<String>, StoreError> {
        self.query(
            "SELECT issuer FROM arara_identities WHERE user_id = $1 ORDER BY issuer",
            &[&user_id],
        )
        .await
        .map_err(|_| StoreError::Unavailable)?
        .iter()
        .map(|row| row.try_get(0).map_err(|_| StoreError::Unavailable))
        .collect()
    }
}

#[cfg(feature = "oracle")]
#[async_trait::async_trait]
impl IdentityStore for crate::db::Oracle {
    async fn resolve(
        &self,
        issuer: &str,
        subject_key: &str,
        link_to: Option<&str>,
    ) -> Result<String, StoreError> {
        use crate::db::DbError;
        const OWNER: &str =
            "SELECT user_id FROM arara_identities WHERE issuer = :1 AND subject_key = :2";
        const INSERT: &str = "
            INSERT INTO arara_identities (issuer, subject_key, user_id)
            SELECT :1, :2, :3 FROM dual
            WHERE :4 = 1 OR EXISTS (SELECT 1 FROM arara_identities WHERE user_id = :5)";
        let issuer = issuer.as_bytes().to_vec();
        let key = subject_key.as_bytes().to_vec();
        let candidate = link_to
            .map_or_else(random_token, str::to_owned)
            .into_bytes();
        let create = i32::from(link_to.is_none());
        let owner = self
            .transaction(move |conn| {
                let lookup = || conn.query_opt::<Vec<u8>>(OWNER, &[&issuer, &key]);
                if let Some(existing) = lookup()? {
                    return Ok(Some(existing));
                }
                match conn.execute(INSERT, &[&issuer, &key, &candidate, &create, &candidate]) {
                    Ok(1) => Ok(Some(candidate)),
                    Ok(_) => Ok(None),
                    // ORA-00001 desfaz a instrução. A transação continua disponível
                    // para conferir se o vencedor da corrida é a mesma conta.
                    Err(DbError::Oracle { oci: Some(1), .. }) => lookup(),
                    Err(error) => Err(error),
                }
            })
            .await
            .map_err(|_| StoreError::Unavailable)?
            .map(String::from_utf8)
            .transpose()
            .map_err(|_| StoreError::Unavailable)?;
        check_owner(owner, link_to)
    }

    async fn issuers(&self, user_id: &str) -> Result<Vec<String>, StoreError> {
        let id = user_id.as_bytes().to_vec();
        self.read(move |conn| {
            conn.query::<Vec<u8>>(
                "SELECT issuer FROM arara_identities WHERE user_id = :1 ORDER BY issuer",
                &[&id],
            )
        })
        .await
        .map_err(|_| StoreError::Unavailable)?
        .into_iter()
        .map(|value| String::from_utf8(value).map_err(|_| StoreError::Unavailable))
        .collect()
    }
}
