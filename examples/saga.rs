//! Reserva local de demonstração com compensação e retomada em outro processo.
//! Em um diretório temporário, configure ARARA_SAGA_PATH e consulte docs/saga.md.
use arara::saga::{Saga, SagaStore, StepError};
use serde_json::{Value, json};
use std::{env, fs, io::ErrorKind, path::PathBuf};

// Um marcador por chave representa a reserva local. Repetições da mesma
// operação preservam a reserva existente ou aceitam sua remoção anterior.
async fn reserve(directory: PathBuf, key: String, create: bool) -> Result<(), StepError> {
    if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(StepError::Retry);
    }
    tokio::task::spawn_blocking(move || {
        let path = directory.join(format!("reserva-{key}"));
        let result = if create {
            fs::File::create_new(path).map(drop)
        } else {
            fs::remove_file(path)
        };
        match result {
            Ok(()) => Ok(()),
            Err(e) if create && e.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(e) if !create && e.kind() == ErrorKind::NotFound => Ok(()),
            _ => Err(StepError::Retry),
        }
    })
    .await
    .map_err(|_| StepError::Retry)?
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let command = env::args().nth(1).unwrap_or_else(|| "concluir".into());
    let path = PathBuf::from(env::var_os("ARARA_SAGA_PATH").ok_or("defina ARARA_SAGA_PATH")?);
    let store = SagaStore::open(&path).await?;
    let directory = path.parent().ok_or("diretório inválido")?.to_owned();
    let release_dir = directory.clone();
    let checkout = Saga::new("venda-demo-v1")?
        .step(
            "reservar",
            move |ctx| {
                let dir = directory.clone();
                async move {
                    println!("Reservando item");
                    reserve(dir, ctx.idempotency_key.clone(), true).await?;
                    Ok(Value::String(ctx.idempotency_key))
                }
            },
            move |ctx| {
                let dir = release_dir.clone();
                async move {
                    println!("Liberando reserva");
                    let key = ctx.outputs["reservar"].as_str().ok_or(StepError::Retry)?;
                    reserve(dir, key.to_owned(), false).await
                }
            },
        )?
        .step(
            "validar",
            |ctx| async move {
                println!("Validando pedido, tentativa {}", ctx.attempt);
                match ctx.input["cenario"].as_str() {
                    Some("recusar") => Err(StepError::Reject),
                    Some("pendente") if ctx.attempt == 1 => Err(StepError::Retry),
                    _ => Ok(Value::Null),
                }
            },
            |_| async { Ok(()) },
        )?;
    let outcome = match command.as_str() {
        "retomar" => store.resume(&checkout, "loja", "pendente").await?,
        "concluir" | "recusar" | "pendente" => {
            store
                .run(&checkout, "loja", &command, json!({"cenario":command}))
                .await?
        }
        _ => return Err("use concluir, recusar, pendente ou retomar".into()),
    };
    println!("Estado final da chamada · {:?}", outcome.status);
    Ok(())
}
