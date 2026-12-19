//! cargo run --features postgres --example postgres
use arara::{
    App, Json, Path,
    axum::http::StatusCode,
    db::{DbResult, Postgres},
};
use serde_json::json;

async fn double(db: Postgres, value: i32) -> DbResult<i64> {
    let row = db
        .query_one("SELECT $1::bigint * 2", &[&i64::from(value)])
        .await?;
    Ok(row.try_get(0)?)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let db = Postgres::from_env().await?;
    App::new()
        .get("/dobro/:valor", move |Path(value): Path<i32>| {
            let db = db.clone();
            async move {
                double(db, value)
                    .await
                    .map(|number| Json(json!({"resultado": number})))
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
            }
        })
        .run("127.0.0.1:3101")
        .await?;
    Ok(())
}
