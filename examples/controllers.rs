//! Execute com `cargo run --no-default-features --example controllers`.
use arara::{
    App, Controller, Inject, Router,
    axum::{http::StatusCode, routing::get},
};
use std::sync::Arc;

trait Mensagens: Send + Sync {
    fn saudacao(&self, nome: &str) -> String;
}
struct BoasVindas;
impl Mensagens for BoasVindas {
    fn saudacao(&self, nome: &str) -> String {
        format!("Olá, {nome}!")
    }
}
struct Visitante {
    nome: String,
}
struct Inicio;

impl Controller for Inicio {
    fn routes(self) -> Router {
        Router::new().route("/", get(saudar))
    }
}

async fn saudar(service: Inject<dyn Mensagens>, pessoa: Inject<Visitante>) -> String {
    service.saudacao(&pessoa.nome)
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let mensagens: Arc<dyn Mensagens> = Arc::new(BoasVindas);
    App::new()
        .shared(mensagens)
        .scoped(|req| {
            let nome = req
                .headers()
                .get("x-nome")
                .map_or(Ok("visitante"), |v| v.to_str())
                .map_err(|_| StatusCode::BAD_REQUEST)?;
            Ok(Visitante { nome: nome.into() })
        })
        .controller(Inicio)
        .run("127.0.0.1:3000")
        .await
}
