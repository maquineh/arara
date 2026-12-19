//! Envia ou recebe um evento. Configure ARARA_DURABLE_BACKEND e a conexão.
use arara::durable::{DurableBus, Event};
use serde_json::json;
use std::env;
use tokio::sync::Notify;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let bus = DurableBus::from_env()
        .await?
        .ok_or("configure ARARA_DURABLE_BACKEND")?;
    let mut result = None;
    match args.as_slice() {
        [cmd, tenant, topic] if cmd == "enviar" => {
            let event = Event::new(tenant, topic, json!({"pedido":42}))?;
            bus.publish(&event).await?;
            result = Some(event);
        }
        [cmd, tenant, topic, ..] if cmd == "receber" && args.len() <= 4 => {
            let group = args.get(3).map_or("default", String::as_str);
            let done = Notify::new();
            bus.consume(
                tenant,
                topic,
                group,
                |event| {
                    result = Some(event);
                    done.notify_one();
                    async { Ok(()) }
                },
                async {
                    tokio::select! { _=done.notified()=>(), _=tokio::signal::ctrl_c()=>() }
                },
            )
            .await?;
        }
        _ => return Err("use enviar TENANT TOPICO ou receber TENANT TOPICO [GRUPO]".into()),
    }
    bus.shutdown().await?;
    if let Some(event) = result {
        println!(
            "{}",
            json!({"id":event.id,"tenant":event.tenant,"topic":event.topic})
        );
    }
    Ok(())
}
