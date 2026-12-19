//! Catálogo local em memória para explorar o portal, sem autenticação.
use arara::{
    App, Json, Path, Query, Router,
    axum::{extract::State, http::StatusCode, routing::get},
    openapi::{self, Field, Kind, Resource},
    portal,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, env, sync::Arc};
use tokio::sync::RwLock;

const TITLE: &str = "API de produtos";
const RESOURCES: &[Resource] = &[Resource {
    name: "Produto",
    path: "/produtos",
    fields: &[
        Field {
            name: "nome",
            kind: Kind::Text {
                min: 1,
                max: 120,
                email: false,
            },
        },
        Field {
            name: "preco_centavos",
            kind: Kind::Integer {
                min: 0,
                max: 999_999_999,
            },
        },
        Field {
            name: "ativo",
            kind: Kind::Boolean,
        },
    ],
}];

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Input {
    nome: String,
    preco_centavos: i64,
    ativo: bool,
}

#[derive(Serialize)]
struct Produto {
    id: i64,
    #[serde(flatten)]
    input: Input,
}

#[derive(Default)]
struct Catalogo {
    ultimo_id: i64,
    produtos: BTreeMap<i64, Produto>,
}

type Db = State<Arc<RwLock<Catalogo>>>;
type Erro = (StatusCode, Json<Value>);

fn erro(status: StatusCode) -> Erro {
    (status, Json(json!({"erro":status.to_string()})))
}

fn validar(p: &Input) -> Result<(), Erro> {
    if p.nome.trim().is_empty()
        || p.nome.contains('\0')
        || p.nome.chars().count() > 120
        || !(0..=999_999_999).contains(&p.preco_centavos)
    {
        return Err(erro(StatusCode::UNPROCESSABLE_ENTITY));
    }
    Ok(())
}

#[derive(Deserialize)]
struct Pagina {
    page: Option<u32>,
    per_page: Option<u32>,
}

async fn listar(db: Db, Query(p): Query<Pagina>) -> Result<Json<Value>, Erro> {
    let page = p.page.unwrap_or(1);
    let per = p.per_page.unwrap_or(20);
    if page == 0 || !(1..=100).contains(&per) {
        return Err(erro(StatusCode::BAD_REQUEST));
    }
    let db = db.read().await;
    let total = db.produtos.len();
    let start = ((page - 1) as usize).saturating_mul(per as usize);
    let items = db
        .produtos
        .values()
        .skip(start)
        .take(per as usize)
        .collect::<Vec<_>>();
    Ok(Json(
        json!({"items":items, "page":page, "per_page":per, "total":total,
                   "total_pages":total.div_ceil(per as usize)}),
    ))
}

async fn consultar(db: Db, Path(id): Path<i64>) -> Result<Json<Value>, Erro> {
    db.read()
        .await
        .produtos
        .get(&id)
        .map(|p| Json(json!(p)))
        .ok_or_else(|| erro(StatusCode::NOT_FOUND))
}

async fn criar(db: Db, Json(input): Json<Input>) -> Result<(StatusCode, Json<Value>), Erro> {
    validar(&input)?;
    let mut db = db.write().await;
    if db.produtos.len() >= 1000 {
        return Err(erro(StatusCode::CONFLICT));
    }
    db.ultimo_id += 1;
    let id = db.ultimo_id;
    db.produtos.insert(id, Produto { id, input });
    Ok((StatusCode::CREATED, Json(json!(db.produtos[&id]))))
}

async fn substituir(
    db: Db,
    Path(id): Path<i64>,
    Json(input): Json<Input>,
) -> Result<Json<Value>, Erro> {
    validar(&input)?;
    let mut db = db.write().await;
    let p = db
        .produtos
        .get_mut(&id)
        .ok_or_else(|| erro(StatusCode::NOT_FOUND))?;
    p.input = input;
    Ok(Json(json!(p)))
}

async fn excluir(db: Db, Path(id): Path<i64>) -> Result<StatusCode, Erro> {
    db.write()
        .await
        .produtos
        .remove(&id)
        .map(|_| StatusCode::NO_CONTENT)
        .ok_or_else(|| erro(StatusCode::NOT_FOUND))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = env::var("ARARA_PORTAL_DEMO_PORT").map_or(Ok(3110), |p| p.parse::<u16>())?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let api = Router::new()
        .route("/produtos", get(listar).post(criar))
        .route(
            "/produtos/{id}",
            get(consultar).put(substituir).delete(excluir),
        )
        .with_state(Arc::new(RwLock::new(Catalogo::default())));
    #[cfg(all(feature = "graphql", feature = "crud"))]
    let (api, sdl) = {
        let routes = arara::graphql::crud_router(api.clone(), RESOURCES, None)?;
        let schema = arara::graphql::crud_sdl(RESOURCES)?;
        (api.merge(routes), Some(schema))
    };
    #[cfg(not(all(feature = "graphql", feature = "crud")))]
    let sdl = None;
    let app = App::new()
        .merge(api)
        .merge(openapi::router(TITLE, RESOURCES, false))
        .merge(portal::router(
            TITLE,
            openapi::document(TITLE, RESOURCES, false),
            sdl,
        ));
    println!("http://{}/portal", listener.local_addr()?);
    arara::axum::serve(listener, app.into_router()).await?;
    Ok(())
}
