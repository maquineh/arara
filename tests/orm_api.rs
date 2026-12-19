//! HTTP em memória pelo Router real, usando um esquema de testes descartável.
//! A execução com banco exige --ignored e ARARA_ORM_TEST=1.
#![cfg(all(feature = "orm", any(feature = "postgres", feature = "oracle")))]
#[allow(dead_code)]
#[path = "../examples/orm_api.rs"]
mod example;

use arara::{
    Router,
    axum::{
        body::{Body, to_bytes},
        http::{Request, header},
    },
    orm::{
        Database, Executor,
        migration::{Migrator, State},
    },
};
use serde_json::{Value, json};
use tower::ServiceExt;

async fn http(app: &Router, method: &str, path: &str, data: Value, expected: u16) -> Value {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(if data.is_null() {
            Body::empty()
        } else {
            Body::from(data.to_string())
        })
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert!(res.headers().contains_key("x-request-id"));
    let status = res.status();
    let body = to_bytes(res.into_body(), 64 * 1024).await.unwrap();
    assert_eq!(status, expected, "{method} {path} retornou {body:?}");
    if body.is_empty() {
        return Value::Null;
    }
    if let Ok(v) = serde_json::from_slice(&body) {
        v
    } else if expected == 422 {
        Value::Null
    } else {
        panic!("resposta fora do contrato JSON")
    }
}

async fn contract(db: Database) {
    let plan = example::estoque::plan(db.dialect());
    let migrator = Migrator::new(&plan)
        .unwrap()
        .with_history("arara_api_migrations")
        .unwrap();
    let status = migrator.status(&db).await.unwrap();
    assert!(
        status.iter().all(|m| m.state == State::Pending),
        "use um esquema de teste vazio"
    );
    assert_eq!(migrator.up(&db).await.unwrap(), [201, 202, 203]);
    assert!(migrator.up(&db).await.unwrap().is_empty());
    let app = example::estoque::app(db.clone()).into_router();
    let cat = http(&app, "POST", "/categorias", json!({"nome":"Livros"}), 201).await;
    let cat_id = cat["id"].as_i64().unwrap();
    assert!(cat_id > 0);
    let cat_route = format!("/categorias/{cat_id}");
    http(
        &app,
        "PUT",
        &cat_route,
        json!({"nome":"Livros d'água"}),
        200,
    )
    .await;
    assert_eq!(
        http(&app, "GET", &cat_route, Value::Null, 200).await["nome"],
        "Livros d'água"
    );
    let data = json!({"nome":"Açaí","categoria_id":cat_id,"preco_centavos":1590});
    let product = http(&app, "POST", "/produtos", data.clone(), 201).await;
    let item = format!("/produtos/{}", product["id"]);
    let duplicate = http(&app, "POST", "/produtos", data.clone(), 201).await;
    let listed = http(&app, "GET", "/produtos?limite=2", Value::Null, 200).await;
    assert_eq!(listed[0]["categoria"]["nome"], "Livros d'água");
    assert_eq!(listed[1]["categoria"]["id"], cat_id);
    let page = http(&app, "GET", "/produtos?inicio=1&limite=1", Value::Null, 200).await;
    assert_eq!(page[0]["id"], duplicate["id"]);
    http(&app, "GET", "/produtos?limite=101", Value::Null, 422).await;
    http(&app, "DELETE", &cat_route, Value::Null, 409).await;
    let duplicate_route = format!("/produtos/{}", duplicate["id"]);
    http(&app, "DELETE", &duplicate_route, Value::Null, 204).await;
    http(&app, "GET", &duplicate_route, Value::Null, 404).await;

    let movements = format!("{item}/movimentos");
    let initial = json!({"delta":10,"referencia":"NF-001"});
    assert_eq!(
        http(&app, "POST", &movements, initial.clone(), 201).await["saldo"],
        10
    );
    // A segunda escrita do movimento falha por unicidade após o UPDATE no saldo.
    http(&app, "POST", &movements, initial, 409).await;
    http(
        &app,
        "POST",
        &movements,
        json!({"delta":-11,"referencia":"SAIDA-001"}),
        409,
    )
    .await;
    let persisted = http(&app, "GET", &item, Value::Null, 200).await;
    assert_eq!(persisted["estoque"], 10);
    // FOR UPDATE serializa dois débitos. Nenhum pode sobrescrever o saldo do outro.
    let (first, second) = tokio::join!(
        http(
            &app,
            "POST",
            &movements,
            json!({"delta":-2,"referencia":"SAIDA-002"}),
            201
        ),
        http(
            &app,
            "POST",
            &movements,
            json!({"delta":-3,"referencia":"SAIDA-003"}),
            201
        ),
    );
    assert_ne!(first["id"], second["id"]);
    let ledger = http(&app, "GET", &movements, Value::Null, 200).await;
    assert_eq!(ledger.as_array().unwrap().len(), 3);
    let mut changed = data;
    changed["preco_centavos"] = json!(1790);
    assert_eq!(
        http(&app, "PUT", &item, changed.clone(), 200).await["estoque"],
        5
    );
    changed["estoque"] = json!(1000);
    http(&app, "PUT", &item, changed, 422).await;
    let stored = http(&app, "GET", &item, Value::Null, 200).await;
    assert_eq!(stored["preco_centavos"], 1790);
    assert_eq!(stored["estoque"], 5);
    http(&app, "DELETE", &item, Value::Null, 409).await;
    let unused = http(
        &app,
        "POST",
        "/categorias",
        json!({"nome":"Sem vínculos"}),
        201,
    )
    .await;
    http(
        &app,
        "DELETE",
        &format!("/categorias/{}", unused["id"]),
        Value::Null,
        204,
    )
    .await;
    assert_eq!(
        http(&app, "GET", "/categorias", Value::Null, 200)
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // Somente depois de instalar todas as três versões neste teste.
    assert_eq!(migrator.down(&db, 3).await.unwrap(), [203, 202, 201]);
}

#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "exige ARARA_ORM_TEST=1 e PostgreSQL descartável com permissão de DDL"]
async fn postgres_http() {
    assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
    contract(Database::from_postgres(
        arara::db::Postgres::from_env().await.unwrap(),
    ))
    .await;
}

#[cfg(feature = "oracle")]
#[tokio::test]
#[ignore = "exige ARARA_ORM_TEST=1 e Oracle descartável com permissão de DDL"]
async fn oracle_http() {
    assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
    contract(Database::from_oracle(
        arara::db::Oracle::from_env().await.unwrap(),
    ))
    .await;
}
