//! Execute com `cargo run --example macros`.
use arara::{App, Json, Path, axum::http::StatusCode, controller};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Clone, Deserialize, Serialize)]
struct Item {
    nome: String,
}

#[derive(Default)]
struct Catalogo {
    itens: RwLock<Vec<Item>>,
}

struct Itens {
    limite: usize,
}

#[controller("/api")]
impl Itens {
    #[get("/itens/:id")]
    async fn consultar(
        Path(id): Path<usize>,
        #[inject] catalogo: Arc<Catalogo>,
    ) -> Result<Json<Item>, StatusCode> {
        catalogo
            .itens
            .read()
            .await
            .get(id)
            .cloned()
            .map(Json)
            .ok_or(StatusCode::NOT_FOUND)
    }

    #[post("/itens")]
    async fn criar(
        &self,
        #[inject] catalogo: Arc<Catalogo>,
        Json(item): Json<Item>,
    ) -> Result<(StatusCode, Json<usize>), StatusCode> {
        if item.nome.trim().is_empty() {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        let mut itens = catalogo.itens.write().await;
        if itens.len() >= self.limite {
            return Err(StatusCode::CONFLICT);
        }
        let id = itens.len();
        itens.push(item);
        Ok((StatusCode::CREATED, Json(id)))
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    App::new()
        .service(Catalogo::default())
        .controller(Itens { limite: 100 })
        .run("127.0.0.1:3000")
        .await
}
