//! Exemplo de publicação e consumo. A fila é exclusiva deste tipo de tarefa.
#![forbid(unsafe_code)]

use arara::jobs::{HandlerError, JobQueue};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GerarRecibo {
    pedido_id: i64,
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => (),
                _ = term.recv() => (),
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [action, tenant, pedido] if action == "publish" => {
            let payload = GerarRecibo {
                pedido_id: pedido.parse()?,
            };
            let queue = JobQueue::from_env().await?;
            let id = queue.publish(tenant, payload).await?;
            println!("Job confirmado {id}");
            queue.close().await?;
        }
        [action] if action == "work" => {
            let queue = JobQueue::<GerarRecibo>::from_env().await?;
            queue
                .work(
                    |job| async move {
                        if job.payload.pedido_id <= 0 {
                            return Err(HandlerError::Reject);
                        }
                        // Substitua por uma operação idempotente. Autorize o tenant e
                        // registre o par (tenant, id) junto com a escrita de negócio.
                        println!("Job processado {} na tentativa {}", job.id, job.attempt);
                        Ok(())
                    },
                    shutdown(),
                )
                .await?;
            queue.close().await?;
        }
        _ => return Err("use publish <tenant> <pedido_id> ou work".into()),
    }
    Ok(())
}
