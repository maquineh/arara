//! Demonstração local. A simulação de uma falha usa uma operação sem efeitos.
use arara::{
    flags::Flags,
    resilience::{Config, Policy},
};
use std::future::ready;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let flags = Flags::from_json(r#"{"catalogo.v2":{"enabled":true,"tenants":["acme"]}}"#)?;
    let version = if flags.enabled("catalogo.v2", Some("acme"), Some("cliente-42")) {
        "v2"
    } else {
        "v1"
    };
    let policy = Policy::new(Config {
        max_concurrent: 8,
        attempts: 3,
        ..Config::default()
    })?;
    let mut attempts = 0;
    let status = policy
        .retry(
            || {
                attempts += 1;
                ready(if attempts == 1 { Err(503) } else { Ok(200) })
            },
            |status| *status == 503,
        )
        .await?;
    println!("Catálogo {version}, status {status} em {attempts} tentativas");
    Ok(())
}
