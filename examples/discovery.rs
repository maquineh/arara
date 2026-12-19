//! Exemplo completo com dois servidores locais. Veja docs/discovery.md.
use arara::{
    App, Inject,
    axum::{self, http::StatusCode},
    discovery::Discovery,
};
use tokio::net::TcpListener;

async fn check(d: Inject<Discovery>) -> StatusCode {
    match d.get("catalogo", "/health").await {
        Ok(r) if r.status.is_success() => StatusCode::OK,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let catalog = TcpListener::bind("127.0.0.1:3101").await?;
    let router = axum::Router::new().route("/health", axum::routing::get(|| async { "ok" }));
    let server = tokio::spawn(async move { axum::serve(catalog, router).await });
    let discovery =
        Discovery::from_env()?.ok_or("configure ARARA_SERVICES ou ARARA_DISCOVERY_URL")?;
    let gateway = TcpListener::bind("127.0.0.1:3100").await?;
    let registration = discovery.start_registration_from_env().await?;
    let app = App::new()
        .service(discovery)
        .get("/check", check)
        .into_router();
    let result = axum::serve(gateway, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await;
    server.abort();
    if let Some(registration) = registration {
        registration.shutdown().await?;
    }
    result?;
    Ok(())
}
