//! Duas leituras do catálogo com o mesmo cliente mTLS. Guia em docs/mesh.md.
use arara::{
    axum::{body::Body, http::Request},
    discovery::Discovery,
    gateway::Gateway,
};
use tower::ServiceExt;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let catalog =
        Discovery::from_env()?.ok_or("configure ARARA_SERVICES com catalogo=https://...")?;
    if std::env::var_os("ARARA_MTLS_CA").is_none() {
        return Err("configure a CA, o certificado e a chave de cliente".into());
    }
    let direct = catalog.get("catalogo", "/produtos/1").await;
    let route = r#"[{
        "prefix":"/gateway/itens",
        "service":"catalogo",
        "upstream_path":"/produtos",
        "methods":["GET"],
        "public":true
    }]"#;
    // A rota de demonstração só existe em memória. Nenhuma porta HTTP é aberta.
    let gateway = Gateway::from_json(None, catalog, route)?;
    let request = Request::get("/gateway/itens/2").body(Body::empty())?;
    let proxy = gateway.router().oneshot(request).await?;
    let direct_ok = direct.as_ref().is_ok_and(|res| res.status.is_success());
    println!(
        "Discovery {}. Gateway HTTP {}.",
        if direct_ok { "OK" } else { "indisponível" },
        proxy.status().as_u16()
    );
    if !direct_ok || !proxy.status().is_success() {
        return Err("falha ao consultar o catálogo".into());
    }
    Ok(())
}
