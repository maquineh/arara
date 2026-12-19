use arara::{App, Json, Path};
use serde_json::json;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    App::new()
        .before(|request| async move { Ok(request) })
        .get("/", || async { "Arara está no ar!" })
        .get("/ola/:nome", |Path(nome): Path<String>| async move {
            Json(json!({"mensagem": format!("Olá, {nome}!")}))
        })
        .after(|mut response| async move {
            response
                .headers_mut()
                .insert("x-app", "arara".parse().unwrap());
            response
        })
        .run("127.0.0.1:3000")
        .await
}
