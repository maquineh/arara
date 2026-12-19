//! Alvo efêmero iniciado por perf/load.py. Responde apenas em loopback.
#[path = "../perf/routes.rs"]
mod routes;

use std::{io, time::Duration};

#[tokio::main(worker_threads = 2)]
async fn main() -> io::Result<()> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    println!(
        "{} {}",
        env!("CARGO_PKG_VERSION"),
        listener.local_addr()?.port()
    );
    // Limita a vida do servidor mesmo em caso de interrupção abrupta do gerador.
    axum::serve(listener, routes::router())
        .with_graceful_shutdown(tokio::time::sleep(Duration::from_secs(150)))
        .await
}
