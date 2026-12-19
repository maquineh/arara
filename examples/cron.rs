//! Dispara um relatório imediatamente e depois a cada dez segundos em UTC.
#![forbid(unsafe_code)]

use arara::cron::Scheduler;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let scheduler = Scheduler::new();
    scheduler.add("relatorio", "*/10 * * * * *", || async {
        println!("Gerando relatório");
        Ok(())
    })?;
    scheduler.run_now("relatorio")?;
    tokio::signal::ctrl_c().await?;
    scheduler.shutdown().await;
    Ok(())
}
