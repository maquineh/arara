//! Painel e catálogo em loopback. Defina ARARA_ADMIN_TOKEN com um segredo próprio.
//! Veja docs/admin.md para gerar a chave e exercitar a API.
use arara::{
    App, Json, Path,
    admin::Admin,
    axum::http::StatusCode,
    controller,
    cron::{JobError, Scheduler},
    discovery::Discovery,
    events::EventBus,
    observability::Observability,
    realtime::EventHub,
};
use serde::{Deserialize, Serialize};
use std::{env, sync::Arc};
use tokio::sync::RwLock;

#[derive(Clone, Deserialize, Serialize)]
struct Produto {
    nome: String,
    centavos: u32,
}

#[derive(Default)]
struct Estoque {
    produtos: RwLock<Vec<Produto>>,
    eventos: Option<EventBus>,
}

struct Catalogo;

#[controller("/api")]
impl Catalogo {
    #[post("/produtos")]
    async fn criar(
        #[inject] db: Arc<Estoque>,
        Json(item): Json<Produto>,
    ) -> Result<(StatusCode, Json<usize>), StatusCode> {
        if item.nome.trim().is_empty() || item.nome.len() > 100 {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        let id = {
            let mut itens = db.produtos.write().await;
            if itens.len() >= 1000 {
                return Err(StatusCode::CONFLICT);
            }
            itens.push(item);
            itens.len()
        };
        if let Some(bus) = &db.eventos {
            let _ = bus.publish("demo", "produtos", id).await;
        }
        Ok((StatusCode::CREATED, Json(id)))
    }

    #[get("/produtos")]
    async fn listar(#[inject] db: Arc<Estoque>) -> Json<Vec<Produto>> {
        Json(db.produtos.read().await.clone())
    }

    #[get("/produtos/:id")]
    async fn buscar(
        Path(id): Path<usize>,
        #[inject] db: Arc<Estoque>,
    ) -> Result<Json<Produto>, StatusCode> {
        let index = id.checked_sub(1).ok_or(StatusCode::NOT_FOUND)?;
        db.produtos
            .read()
            .await
            .get(index)
            .cloned()
            .map(Json)
            .ok_or(StatusCode::NOT_FOUND)
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = env::var("ARARA_ADMIN_DEMO_PORT").map_or(Ok(3107), |s| s.parse::<u16>())?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let address = listener.local_addr()?;
    let metrics = Observability::from_env("catalogo")?;
    let jobs = Scheduler::new();
    let bus = EventBus::from_env(EventHub::default()).await?;
    let mut panel =
        Admin::with_token("catalogo", &env::var("ARARA_ADMIN_TOKEN")?, metrics.clone())?
            .scheduler(jobs.clone());
    if let Some(b) = &bus {
        panel = panel.event_bus(b.clone());
        let sender = b.clone();
        jobs.add("publicar-status", "*/15 * * * * *", move || {
            let sender = sender.clone();
            async move {
                sender
                    .publish("demo", "status", "online")
                    .await
                    .map_err(|_| JobError)
            }
        })?;
    }
    let discovery = match Discovery::from_env()? {
        Some(catalog) => catalog,
        None => Discovery::new(
            None,
            "demo",
            Some(&format!("catalogo=http://{address}")),
            Default::default(),
        )?,
    };
    panel = panel.discovery(discovery.clone());
    jobs.add("verificar-catalogo", "*/10 * * * * *", move || {
        let client = discovery.clone();
        async move {
            let res = client
                .get("catalogo", "/health")
                .await
                .map_err(|_| JobError)?;
            res.status.is_success().then_some(()).ok_or(JobError)
        }
    })?;
    let app = App::new()
        .service(Estoque {
            eventos: bus.clone(),
            ..Estoque::default()
        })
        .controller(Catalogo)
        .get("/health", async || "ok")
        .merge(panel.cluster_from_env()?.router());
    println!("Arara Admin em http://{address}/admin");
    let result = arara::axum::serve(listener, metrics.instrument(app).into_router())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await;
    jobs.shutdown().await;
    if let Some(b) = bus {
        b.shutdown().await;
    }
    metrics.shutdown().await?;
    Ok(result?)
}
