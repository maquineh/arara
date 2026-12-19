//! Execute duas instâncias alternando o modo "ouvir" e "enviar".
use arara::{events::EventBus, realtime::EventHub};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
struct Pedido {
    id: u64,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bus = EventBus::from_env(EventHub::default())
        .await?
        .ok_or("defina ARARA_EVENT_BUS_URL")?;
    match std::env::args().nth(1).as_deref() {
        Some("ouvir") => {
            let mut pedidos = bus.subscribe::<Pedido>("acme", "pedido.criado")?;
            println!("Aguardando pedidos. Use Ctrl+C para sair.");
            loop {
                tokio::select! {
                    event = pedidos.recv() => println!("Pedido criado #{}", event?.id),
                    _ = tokio::signal::ctrl_c() => break,
                }
            }
        }
        Some("enviar") => {
            bus.publish("acme", "pedido.criado", Pedido { id: 42 })
                .await?
        }
        _ => return Err("escolha ouvir ou enviar".into()),
    }
    bus.shutdown().await;
    Ok(())
}
