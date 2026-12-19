//! O mesmo contrato de vínculos roda localmente em SQLite. Para PostgreSQL
//! e Oracle, use um esquema descartável já migrado. Veja docs/identidades-sql.md.
#![cfg(feature = "auth")]

use arara::auth::{IdentityStore, StoreError};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

fn key() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

async fn account_contract(db: &dyn IdentityStore) {
    let root = format!("https://{:032x}.example.invalid", rand::random::<u128>());
    let first = format!("{root}/realm");
    let second = format!("{root}/realm-b");
    let third = format!("{root}/realm-c");
    let unique = key();
    // As duas tentativas de primeiro acesso devem voltar com a mesma conta.
    let (a, b) = tokio::join!(
        db.resolve(&first, &unique, None),
        db.resolve(&first, &unique, None),
    );
    let alice = a.unwrap();
    assert_eq!(b.unwrap(), alice);
    assert_eq!(alice.len(), 43);

    let bob = db.resolve(&first, &key(), None).await.unwrap();
    assert_ne!(alice, bob);
    // Apenas um dos usuários pode vincular a mesma identidade externa.
    let shared = key();
    let (left, right) = tokio::join!(
        db.resolve(&second, &shared, Some(&alice)),
        db.resolve(&second, &shared, Some(&bob)),
    );
    let (winner, loser) = match (left, right) {
        (Ok(id), Err(StoreError::Conflict)) if id == alice => (&alice, &bob),
        (Err(StoreError::Conflict), Ok(id)) if id == bob => (&bob, &alice),
        _ => panic!("a mesma identidade não pode ser atribuída a duas contas"),
    };
    assert_eq!(db.resolve(&second, &shared, None).await.unwrap(), *winner);
    assert_eq!(
        db.resolve(&second, &shared, Some(winner)).await.unwrap(),
        *winner
    );
    assert_eq!(
        db.resolve(&second, &shared, Some(loser)).await,
        Err(StoreError::Conflict)
    );
    assert_eq!(
        db.resolve(&second, &key(), Some(winner)).await,
        Err(StoreError::Conflict)
    );
    assert_eq!(
        db.issuers(winner).await.unwrap(),
        [first.as_str(), second.as_str()]
    );
    assert_eq!(db.issuers(loser).await.unwrap(), [first.as_str()]);

    let absent = key();
    assert_eq!(
        db.resolve(&third, &key(), Some(&absent)).await,
        Err(StoreError::Conflict)
    );
    assert!(db.issuers(&absent).await.unwrap().is_empty());
    // Mesmo sujeito em outro issuer (caminho com caixa distinta) é outra conta.
    let distinct = db
        .resolve(&format!("{root}/Realm"), &unique, None)
        .await
        .unwrap();
    assert_ne!(alice, distinct);

    // Duas identidades diferentes não podem ocupar o mesmo par conta/emissor.
    let (left, right) = (key(), key());
    let (x, y) = tokio::join!(
        db.resolve(&third, &left, Some(&alice)),
        db.resolve(&third, &right, Some(&alice)),
    );
    assert!(matches!(
        (x, y),
        (Ok(id), Err(StoreError::Conflict)) | (Err(StoreError::Conflict), Ok(id))
            if id == alice
    ));
}

#[tokio::test]
async fn sqlite_accounts() {
    let db = arara::auth::SqliteStore::memory().unwrap();
    account_contract(&db).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "requer PostgreSQL de teste com sql/postgres.sql"]
async fn postgres_accounts() {
    assert_eq!(
        std::env::var("ARARA_TEST_ACCOUNTS").as_deref(),
        Ok("1"),
        "use um esquema descartável e defina ARARA_TEST_ACCOUNTS=1"
    );
    let db = arara::db::Postgres::from_env().await.unwrap();
    account_contract(&db).await;
}

#[cfg(feature = "oracle")]
#[tokio::test]
#[ignore = "requer Oracle de teste com sql/oracle.sql e Oracle Client"]
async fn oracle_accounts() {
    assert_eq!(
        std::env::var("ARARA_TEST_ACCOUNTS").as_deref(),
        Ok("1"),
        "use um esquema descartável e defina ARARA_TEST_ACCOUNTS=1"
    );
    let db = arara::db::Oracle::from_env().await.unwrap();
    account_contract(&db).await;
}
