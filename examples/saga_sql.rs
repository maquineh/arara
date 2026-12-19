//! Execute "iniciar" e "retomar" em processos distintos com o mesmo diário.
use arara::{
    db::Postgres,
    orm::Database,
    saga::{Saga, SagaStore, StepError},
};
use serde_json::json;
use std::env;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let db = Database::from_postgres(Postgres::from_env().await?);
    let store = SagaStore::from_sql_env(db)?.ok_or("defina ARARA_SAGA_SQL=1")?;
    let command = env::args().nth(1).unwrap_or_else(|| "plan".into());
    if command == "plan" || command == "migrate" {
        let plan = if command == "plan" {
            store.plan().await?
        } else {
            store.migrate().await?
        };
        for ddl in plan.statements {
            println!("{ddl};");
        }
        return Ok(());
    }
    if !store.plan().await?.is_empty() {
        return Err("revise plan e execute migrate no banco de demonstração".into());
    }
    let id = env::args().nth(2).ok_or("informe o ID do pedido")?;
    let checkout = Saga::new("compra-sql-demo-v1")?
        .step(
            "calcular",
            |ctx| async move {
                println!("Calculando pedido na tentativa {}", ctx.attempt);
                Ok(json!({"centavos": 1250}))
            },
            |_| async { Ok(()) },
        )?
        .step(
            "confirmar",
            |ctx| async move {
                println!("Confirmando pedido na tentativa {}", ctx.attempt);
                // Simula indisponibilidade transitória da confirmação.
                if ctx.attempt == 1 {
                    return Err(StepError::Retry);
                }
                Ok(ctx.outputs["calcular"].clone())
            },
            |_| async { Ok(()) },
        )?;
    let outcome = match command.as_str() {
        "iniciar" => store.run(&checkout, "loja", &id, json!({})).await?,
        "retomar" => store.resume(&checkout, "loja", &id).await?,
        _ => return Err("use plan, migrate, iniciar ou retomar".into()),
    };
    println!("Estado da compra · {:?}", outcome.status);
    Ok(())
}
