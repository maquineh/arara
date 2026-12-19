#![cfg_attr(not(any(feature = "postgres", feature = "oracle")), allow(dead_code))]
//! Execute "arara-migrate postgres ./migrations up" primeiro.
//! A demonstração desfaz o DML ao final. A sequência de IDs pode avançar.
use arara_orm::{Database, Error, Model, Op, Result};

#[derive(Debug, Model, PartialEq)]
#[arara(table = "livros")]
struct Livro {
    #[arara(generated)]
    id: i64,
    titulo: String,
    autor: String,
    ano: i32,
}

async fn demo(db: Database) -> Result<()> {
    let tx = db.begin().await?;
    let livro = tx
        .model::<Livro>()
        .create(&Livro {
            id: 0,
            titulo: "As águas do Rio Negro".into(),
            autor: "Autora de exemplo".into(),
            ano: 2025,
        })
        .await?;
    println!("ID atribuído pelo banco = {}", livro.id);
    let mut atual = tx
        .model::<Livro>()
        .for_update()
        .get(livro.id)
        .await?
        .ok_or(Error::NotFound)?;
    atual.ano = 2026;
    let n = tx.model::<Livro>().save(&atual).await?;
    assert_eq!(n, 1);
    let encontrados = tx
        .model::<Livro>()
        .filter(Livro::COL_ID, livro.id)
        .filter_op(Livro::COL_ANO, Op::Ge, 2026)
        .order_by(Livro::COL_TITULO)
        .limit(10)
        .find()
        .await?;
    println!("Após a atualização = {encontrados:?}");
    assert_eq!(encontrados, [atual]);
    let n = tx.model::<Livro>().filter("id", livro.id).delete().await?;
    assert_eq!(n, 1);
    tx.rollback().await?;
    assert_eq!(db.model::<Livro>().get(livro.id).await?, None);
    println!("CRUD conferido. Transação de exemplo revertida.");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        #[cfg(feature = "postgres")]
        Some("postgres") => {
            demo(Database::from_postgres(
                arara_orm::db::Postgres::from_env().await?,
            ))
            .await
        }
        #[cfg(feature = "oracle")]
        Some("oracle") => {
            demo(Database::from_oracle(
                arara_orm::db::Oracle::from_env().await?,
            ))
            .await
        }
        _ => Err(Error::Invalid(
            "use livros postgres ou livros oracle com a feature correspondente",
        )),
    }
}
