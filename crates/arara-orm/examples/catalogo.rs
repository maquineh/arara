//! Catálogo independente do Arara Web. Use um esquema exclusivo de desenvolvimento.
//! A ação padrão mostra o plano. Somente "up" aplica DDL e "demo" desfaz o DML.
use arara_orm::{Database, Error, Hooks, Model, NaiveDateTime, Preload, Result, Transaction};

#[derive(Model)]
#[arara(table = "demo_categorias")]
struct Categoria {
    id: i64,
    nome: String,
    #[arara(skip)]
    produtos: Vec<Produto>,
}

#[derive(Model, Clone)]
#[arara(table = "demo_produtos", hooks)]
struct Produto {
    id: i64,
    categoria_id: i64,
    nome: String,
    #[arara(soft_delete)]
    excluido_em: Option<NaiveDateTime>,
    #[arara(skip)]
    variantes: Vec<Variante>,
}

impl Hooks for Produto {
    fn before_create(&mut self) -> Result<()> {
        self.nome = self.nome.trim().to_owned();
        if self.nome.is_empty() {
            return Err(Error::Invalid("produto sem nome"));
        }
        Ok(())
    }
}

#[derive(Model, Clone)]
#[arara(table = "demo_variantes")]
struct Variante {
    id: i64,
    produto_id: i64,
    cor: String,
}

async fn conectar(driver: &str) -> Result<Database> {
    match driver {
        #[cfg(feature = "postgres")]
        "postgres" => Ok(Database::from_postgres(
            arara_orm::db::Postgres::from_env().await?,
        )),
        #[cfg(feature = "oracle")]
        "oracle" => Ok(Database::from_oracle(
            arara_orm::db::Oracle::from_env().await?,
        )),
        _ => Err(Error::Invalid(
            "escolha postgres ou oracle e habilite a feature correspondente",
        )),
    }
}

async fn plano(db: &Database) -> Result<Vec<String>> {
    let mut sql = db.plan_migration::<Categoria>().await?.statements;
    sql.extend(db.plan_migration::<Produto>().await?.statements);
    sql.extend(db.plan_migration::<Variante>().await?.statements);
    Ok(sql)
}

async fn carregar(tx: &Transaction) -> Result<Categoria> {
    let variantes = Preload::<Produto>::new()
        .has_many::<Variante>(Variante::COL_PRODUTO_ID, |p, itens| p.variantes = itens);
    let produtos = Preload::<Categoria>::new().has_many_with::<Produto>(
        Produto::COL_CATEGORIA_ID,
        |c, itens| c.produtos = itens,
        variantes,
    );
    tx.model::<Categoria>()
        .preload(produtos)
        .get(1)
        .await?
        .ok_or(Error::NotFound)
}

async fn demonstrar(tx: &Transaction) -> Result<()> {
    if tx.model::<Categoria>().count().await? != 0
        || tx.model::<Produto>().count().await? != 0
        || tx.model::<Produto>().only_deleted().count().await? != 0
        || tx.model::<Variante>().count().await? != 0
    {
        return Err(Error::Invalid("use tabelas de demonstração vazias"));
    }
    tx.model::<Categoria>()
        .create(&Categoria {
            id: 1,
            nome: "Papelaria".into(),
            produtos: vec![],
        })
        .await?;

    let produtos = [(10, "  Caderno  "), (20, " Caneta ")].map(|(id, nome)| Produto {
        id,
        categoria_id: 1,
        nome: nome.into(),
        excluido_em: None,
        variantes: vec![],
    });
    tx.model::<Produto>()
        .create_in_batches(&produtos, 25)
        .await?;
    let variantes =
        [(101, 10, "azul"), (102, 10, "verde"), (201, 20, "preta")].map(|(id, produto_id, cor)| {
            Variante {
                id,
                produto_id,
                cor: cor.into(),
            }
        });
    tx.model::<Variante>()
        .create_in_batches(&variantes, 2)
        .await?;

    let caneta = || tx.model::<Produto>().filter(Produto::COL_ID, 20);
    let removidos = caneta().delete().await?;
    let visiveis = carregar(tx).await?.produtos;
    if removidos != 1
        || tx.model::<Produto>().only_deleted().count().await? != 1
        || visiveis.len() != 1
        || visiveis[0].nome != "Caderno"
        || visiveis[0].variantes.len() != 2
    {
        return Err(Error::Invalid(
            "resultado inesperado após a exclusão lógica",
        ));
    }
    println!("Após excluir Caneta, o preload retornou apenas Caderno e suas duas variantes.");
    if caneta().restore().await? != 1 {
        return Err(Error::Invalid("o produto não foi restaurado"));
    }
    let categoria = carregar(tx).await?;
    if categoria.produtos.len() != 2
        || !categoria
            .produtos
            .iter()
            .any(|p| p.nome == "Caneta" && p.variantes.len() == 1 && p.variantes[0].cor == "preta")
    {
        return Err(Error::Invalid("resultado inesperado após a restauração"));
    }
    for p in categoria.produtos {
        let cores: Vec<_> = p.variantes.iter().map(|v| v.cor.as_str()).collect();
        println!("{} / {} / {}", categoria.nome, p.nome, cores.join(", "));
    }
    Ok(())
}

async fn executar(db: &Database, acao: &str) -> Result<()> {
    let sql = plano(db).await?;
    match acao {
        "plan" => {
            println!("Comandos pendentes = {}", sql.len());
            for comando in sql {
                println!("{comando}");
            }
        }
        "up" => {
            db.auto_migrate::<Categoria>().await?;
            db.auto_migrate::<Produto>().await?;
            db.auto_migrate::<Variante>().await?;
            if !plano(db).await?.is_empty() {
                return Err(Error::Migration("ainda há alterações pendentes".into()));
            }
            println!("Esquema do catálogo atualizado.");
        }
        "demo" => {
            if !sql.is_empty() {
                return Err(Error::Invalid("revise o plano e execute up antes de demo"));
            }
            let tx = db.begin().await?;
            let resultado = demonstrar(&tx).await;
            match (resultado, tx.rollback().await) {
                (Err(operation), Err(rollback)) => {
                    return Err(Error::Rollback {
                        operation: Box::new(operation),
                        rollback: Box::new(rollback),
                    });
                }
                (Err(e), _) | (_, Err(e)) => return Err(e),
                (Ok(()), Ok(())) => println!("Demonstração concluída e transação revertida."),
            }
        }
        _ => return Err(Error::Invalid("ação desconhecida")),
    }
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let driver = args.next().unwrap_or_default();
    if matches!(driver.as_str(), "-h" | "--help") {
        println!("catalogo <postgres|oracle> [plan|up|demo] (padrão plan)");
        return Ok(());
    }
    let acao = args.next().unwrap_or_else(|| "plan".into());
    if driver.is_empty()
        || args.next().is_some()
        || !matches!(acao.as_str(), "plan" | "up" | "demo")
    {
        return Err(Error::Invalid(
            "use catalogo <postgres|oracle> [plan|up|demo]",
        ));
    }
    executar(&conectar(&driver).await?, &acao).await
}
