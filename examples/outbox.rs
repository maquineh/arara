//! Uma aplicação PostgreSQL de teste. Veja o roteiro em docs/outbox.md.
use arara::{
    db::Postgres,
    durable::{DurableBus, Event, HandlerError},
    orm::{Database, Model},
    outbox::Outbox,
};
use serde_json::json;
use tokio::sync::Notify;

#[derive(Model)]
#[arara(table = "demo_outbox_pedidos", crate_path = "arara::orm")]
struct Pedido {
    #[arara(generated)]
    id: i64,
    quantidade: i32,
}

#[derive(Model)]
#[arara(table = "demo_outbox_reservas", crate_path = "arara::orm")]
struct Reserva {
    id: i64,
    quantidade: i32,
}

async fn receber(queue: &Outbox, event: Event) -> Result<(), HandlerError> {
    let id = event.data["id"].as_i64().ok_or(HandlerError::Reject)?;
    let quantidade = event.data["quantidade"]
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .filter(|n| *n > 0)
        .ok_or(HandlerError::Reject)?;
    let applied = queue
        .consume_once("estoque", &event, async |tx| {
            tx.model::<Reserva>()
                .create(&Reserva { id, quantidade })
                .await?;
            Ok(())
        })
        .await
        .map_err(|_| HandlerError::Retry)?;
    println!("Reserva do pedido {id}. Novo efeito no banco = {applied}");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let command = std::env::args().nth(1).unwrap_or_else(|| "plan".into());
    let db = Database::from_postgres(Postgres::from_env().await?);
    let queue = Outbox::new(db.clone(), "acme", None)?;
    match command.as_str() {
        "plan" | "migrate" => {
            let plans = if command == "plan" {
                [
                    queue.plan().await?,
                    db.plan_migration::<Pedido>().await?,
                    db.plan_migration::<Reserva>().await?,
                ]
            } else {
                [
                    queue.migrate().await?,
                    db.auto_migrate::<Pedido>().await?,
                    db.auto_migrate::<Reserva>().await?,
                ]
            };
            for statement in plans.into_iter().flat_map(|p| p.statements) {
                println!("{statement};");
            }
        }
        "create" => {
            let id = queue
                .transaction(async |tx| {
                    let pedido = tx
                        .model::<Pedido>()
                        .create(&Pedido {
                            id: 0,
                            quantidade: 2,
                        })
                        .await?;
                    let event = Event::new(
                        "acme",
                        "pedidos",
                        json!({"id":pedido.id,"quantidade":pedido.quantidade}),
                    )
                    .map_err(|_| arara::orm::Error::Invalid("evento inválido"))?;
                    queue.enqueue(tx, &event).await?;
                    Ok(pedido.id)
                })
                .await?;
            println!("Pedido {id} e evento confirmados na mesma transação.");
        }
        "status" => println!("{:?}", queue.snapshot().await?),
        "dispatch" | "consume" => {
            let bus = DurableBus::from_env()
                .await?
                .ok_or("configure ARARA_DURABLE_BACKEND")?;
            if command == "dispatch" {
                println!("{:?}", queue.dispatch_once(&bus).await?);
            } else {
                let done = Notify::new();
                let queue = &queue;
                let done = &done;
                bus.consume(
                    "acme",
                    "pedidos",
                    "default",
                    |event| async move {
                        let result = receber(queue, event).await;
                        done.notify_one();
                        result
                    },
                    async {
                        tokio::select! { _=done.notified()=>(), _=tokio::signal::ctrl_c()=>() }
                    },
                )
                .await?;
            }
            bus.shutdown().await?;
        }
        _ => return Err("use plan, migrate, create, status, dispatch ou consume".into()),
    }
    Ok(())
}
