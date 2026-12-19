//! Demonstração local sem autenticação. Abra http://127.0.0.1:3106/.
use arara::{
    App, Html, IntoResponse,
    axum::{
        Extension,
        extract::ws::{Message, WebSocketUpgrade},
        http::{HeaderMap, StatusCode, header},
        response::Response,
    },
    realtime::{EventHub, StreamScope},
};
use serde_json::json;
use std::time::Duration;

async fn echo(
    Extension(hub): Extension<EventHub>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    if !hub.accepts_origin(&headers) {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(ws
        .max_frame_size(1024)
        .max_message_size(1024)
        .on_upgrade(|mut socket| async move {
            while let Some(Ok(message)) = socket.recv().await {
                match message {
                    Message::Text(text) => {
                        if socket.send(Message::Text(text)).await.is_err() {
                            break;
                        }
                    }
                    Message::Close(_) | Message::Binary(_) => break,
                    _ => {}
                }
            }
        }))
}

async fn index() -> impl IntoResponse {
    (
        [(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; connect-src 'self' ws://127.0.0.1:3106; base-uri 'none'; frame-ancestors 'none'; object-src 'none'",
        )],
        Html(include_str!("streams/index.html")),
    )
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let hub = EventHub::default().allow_origin("http://127.0.0.1:3106")?;
    let clock = hub
        .router("relogio")
        .layer(Extension(StreamScope::new("demo", None)));
    let echo_route = arara::Router::new()
        .route("/eco", arara::axum::routing::get(echo))
        .layer(Extension(hub.clone()));
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(1));
        let mut seq = 0_u64;
        loop {
            timer.tick().await;
            seq += 1;
            hub.publish("demo", "relogio", json!({"seq":seq}));
        }
    });
    println!("Abra http://127.0.0.1:3106/ para acompanhar os eventos");
    App::new()
        .get("/", index)
        .get("/app.js", || async {
            (
                [(header::CONTENT_TYPE, "text/javascript")],
                include_str!("streams/app.js"),
            )
        })
        .get("/app.css", || async {
            (
                [(header::CONTENT_TYPE, "text/css")],
                include_str!("streams/app.css"),
            )
        })
        .mount("/relogio", clock)
        .merge(echo_route)
        .run("127.0.0.1:3106")
        .await?;
    Ok(())
}
