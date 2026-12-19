//! O benchmark em memória e o servidor local usam os mesmos handlers e filtros.
use arara::{App, Inject, Json, Path, Router, axum::http::StatusCode};
use serde::{Deserialize, Serialize};

struct Catalogo {
    preco_centavos: u32,
}

#[derive(Serialize)]
struct Produto {
    id: u32,
    preco_centavos: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pedido {
    quantidade: u16,
}

#[derive(Serialize)]
struct Cotacao {
    total_centavos: u32,
}

async fn produto(Path(id): Path<u32>, catalogo: Inject<Catalogo>) -> Json<Produto> {
    Json(Produto {
        id,
        preco_centavos: catalogo.preco_centavos,
    })
}

async fn cotacao(
    catalogo: Inject<Catalogo>,
    Json(pedido): Json<Pedido>,
) -> Result<Json<Cotacao>, StatusCode> {
    if !(1..=100).contains(&pedido.quantidade) {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    Ok(Json(Cotacao {
        total_centavos: u32::from(pedido.quantidade) * catalogo.preco_centavos,
    }))
}

pub fn router() -> Router {
    App::new()
        .body_limit(1024)
        .service(Catalogo {
            preco_centavos: 250,
        })
        .get("/ping", async || "ok")
        .get("/produtos/:id", produto)
        .post("/cotacao", cotacao)
        .into_router()
}
