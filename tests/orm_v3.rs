//! Contrato do ORM pela reexportação do Arara. Use um esquema de teste exclusivo.
#![cfg(all(feature = "orm", any(feature = "postgres", feature = "oracle")))]

use arara::{
    App, Json, Path, Router,
    axum::{
        Extension,
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    },
    orm::{Database, Error, Executor, Hooks, Model, NaiveDateTime, Preload, Result, Statement},
};
use serde_json::{Value, json};
use tower::ServiceExt;

#[derive(Clone, Model)]
#[arara(table = "arara_t_web_v3_itens", crate_path = "arara::orm", hooks)]
struct Item {
    id: i64,
    nome: String,
    pai_id: Option<i64>,
    #[arara(skip)]
    filhos: Vec<Item>,
    #[arara(soft_delete)]
    deleted_at: Option<NaiveDateTime>,
}

impl Hooks for Item {
    fn before_create(&mut self) -> Result<()> {
        self.nome = self.nome.trim().to_owned();
        if self.nome.is_empty() {
            return Err(Error::Invalid("nome obrigatório"));
        }
        Ok(())
    }
}

async fn inserir(Extension(db): Extension<Database>, Json(nomes): Json<Vec<String>>) -> StatusCode {
    let itens: Vec<_> = (1_i64..)
        .zip(nomes)
        .map(|(id, nome)| Item {
            id,
            nome,
            pai_id: (id > 1).then_some(id - 1),
            filhos: vec![],
            deleted_at: None,
        })
        .collect();
    match db.model::<Item>().create_in_batches(&itens, 2).await {
        Ok(_) => StatusCode::CREATED,
        Err(Error::Invalid(_)) => StatusCode::UNPROCESSABLE_ENTITY,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

async fn listar(Extension(db): Extension<Database>) -> Json<Vec<String>> {
    let ativos = db.model::<Item>().order_by("id").find().await.unwrap();
    Json(ativos.into_iter().map(|item| item.nome).collect())
}

async fn chamar(router: &Router, metodo: &str, rota: &str, dados: Value, esperado: u16) -> Value {
    let req = Request::builder()
        .method(metodo)
        .uri(rota)
        .header("content-type", "application/json")
        .body(if dados.is_null() {
            Body::empty()
        } else {
            Body::from(dados.to_string())
        })
        .unwrap();
    let resposta = router.clone().oneshot(req).await.unwrap();
    assert_eq!(resposta.status(), esperado, "{metodo} {rota}");
    let corpo = to_bytes(resposta.into_body(), 4096).await.unwrap();
    if corpo.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&corpo).unwrap()
    }
}

async fn exercitar(db: Database) -> Result<()> {
    assert!(db.auto_migrate::<Item>().await?.is_empty());
    let app = App::new()
        .orm(db.clone())
        .get("/itens", listar)
        .post("/itens", inserir)
        .delete(
            "/itens/:id",
            |Extension(db): Extension<Database>, Path(id): Path<i64>| async move {
                Json(db.model::<Item>().filter("id", id).delete().await.unwrap())
            },
        )
        .into_router();

    // A rejeição pelo hook no segundo lote precisa desfazer o primeiro.
    chamar(&app, "POST", "/itens", json!(["A", "B", "  "]), 422).await;
    assert_eq!(db.model::<Item>().with_deleted().count().await?, 0);
    chamar(&app, "POST", "/itens", json!([" A ", "B", " C "]), 201).await;
    assert_eq!(
        chamar(&app, "DELETE", "/itens/2", Value::Null, 200).await,
        1
    );
    assert_eq!(
        chamar(&app, "GET", "/itens", Value::Null, 200).await,
        json!(["A", "C"])
    );
    assert_eq!(db.model::<Item>().only_deleted().count().await?, 1);
    let todos = db
        .model::<Item>()
        .with_deleted()
        .order_by("id")
        .find()
        .await?;
    assert_eq!(todos.len(), 3);
    assert!(todos[1].deleted_at.is_some());
    // O filho excluído não pode reaparecer por um preload aninhado.
    let arvore = Preload::<Item>::new().has_many_with::<Item>(
        "pai_id",
        |pai, filhos| pai.filhos = filhos,
        Preload::new().has_many::<Item>("pai_id", |pai, filhos| pai.filhos = filhos),
    );
    let raiz = db
        .model::<Item>()
        .preload(arvore.clone())
        .get(1)
        .await?
        .unwrap();
    assert!(raiz.filhos.is_empty());
    assert_eq!(db.model::<Item>().filter("id", 2).restore().await?, 1);
    let raiz = db.model::<Item>().preload(arvore).get(1).await?.unwrap();
    assert_eq!(raiz.filhos[0].filhos[0].nome, "C");
    assert_eq!(
        chamar(&app, "GET", "/itens", Value::Null, 200).await,
        json!(["A", "B", "C"])
    );
    assert_eq!(db.model::<Item>().filter("id", 3).force_delete().await?, 1);
    assert_eq!(db.model::<Item>().with_deleted().count().await?, 2);
    Ok(())
}

async fn contrato(db: Database) -> Result<()> {
    let plano = db.plan_migration::<Item>().await?;
    assert!(
        matches!(plano.statements.as_slice(), [sql] if sql.starts_with("CREATE TABLE ")),
        "a tabela de teste precisa estar ausente"
    );
    let aplicado = db.auto_migrate::<Item>().await?;
    assert_eq!(aplicado.statements, plano.statements);
    // Mesmo se uma asserção falhar, remova apenas a tabela que o teste criou.
    let resultado = tokio::spawn(exercitar(db.clone())).await;
    db.run(Statement::new(
        format!("DROP TABLE {}", Item::TABLE),
        vec![],
        vec![],
    ))
    .await?;
    resultado.unwrap()
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "requer ARARA_ORM_TEST=1 e PostgreSQL descartável com DDL"]
async fn postgres_web_v3() -> Result<()> {
    assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
    contrato(Database::from_postgres(
        arara::db::Postgres::from_env().await?,
    ))
    .await
}

#[cfg(feature = "oracle")]
#[tokio::test]
#[ignore = "requer ARARA_ORM_TEST=1, Oracle Client e esquema descartável com DDL"]
async fn oracle_web_v3() -> Result<()> {
    assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
    contrato(Database::from_oracle(arara::db::Oracle::from_env().await?)).await
}
