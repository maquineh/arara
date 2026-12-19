//! Um destino e um gateway HTTP locais. Somente GET público em /gateway/itens.
use arara::{App, Json, Path, discovery::Discovery, gateway::Gateway};
use serde_json::json;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let upstream = App::new()
        .get("/produtos", async || Json(json!(["café", "cacau"])))
        .get("/produtos/:id", async |Path(id): Path<u32>| {
            Json(json!({"id":id}))
        });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let services = format!("catalogo=http://{}", listener.local_addr()?);
    let discovery = Discovery::new(None, "local", Some(&services), Default::default())?;
    let rules = r#"[{
        "prefix":"/gateway/itens",
        "service":"catalogo",
        "upstream_path":"/produtos",
        "methods":["GET"],
        "public":true
    }]"#;
    let gateway = Gateway::from_json(None, discovery, rules)?;
    let proxy = App::new().merge(gateway.router());
    println!("GET http://127.0.0.1:3108/gateway/itens/42");
    tokio::select! {
        result = arara::axum::serve(listener, upstream.into_router()) => result?,
        result = proxy.run("127.0.0.1:3108") => result?,
        result = tokio::signal::ctrl_c() => result?,
    }
    Ok(())
}
