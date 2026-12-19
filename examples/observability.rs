//! cargo run --no-default-features --features observability --example observability
use arara::{
    App,
    axum::{self, http::StatusCode},
    observability::Observability,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bind = std::env::var("ARARA_BIND").unwrap_or_else(|_| "127.0.0.1:3000".into());
    let obs = Observability::from_env("arara-demo")?;
    let app = App::new()
        .get("/", || async { "Arara" })
        .get("/hello/:name", || async { "Olá!" })
        .get("/failure", || async { StatusCode::SERVICE_UNAVAILABLE });
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    println!("Arara em http://{}", listener.local_addr()?);
    let result = axum::serve(listener, obs.instrument(app).into_router())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await;
    obs.shutdown().await?;
    Ok(result?)
}
