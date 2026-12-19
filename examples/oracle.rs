//! cargo run --features oracle --example oracle
use arara::{App, Json, Path, axum::http::StatusCode, db::Oracle};
use serde_json::json;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let db = Oracle::from_env().await?;
    App::new()
        .get("/dobro/:valor", move |Path(value): Path<i32>| {
            let db = db.clone();
            async move {
                db.read(move |session| {
                    session.query_one::<i64>("SELECT :1 * 2 FROM DUAL", &[&value])
                })
                .await
                .map(|number| Json(json!({"resultado": number})))
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
            }
        })
        .run("127.0.0.1:3102")
        .await?;
    Ok(())
}
