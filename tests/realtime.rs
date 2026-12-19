#![cfg(feature = "realtime")]

use arara::{
    App, Router,
    axum::{
        Extension,
        body::Body,
        http::{Request, StatusCode, header},
    },
    realtime::{EventHub, StreamScope},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::{net::TcpListener, sync::broadcast::error::RecvError, time::timeout};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Error, Message, client::IntoClientRequest, protocol::frame::coding::CloseCode},
};
use tower::ServiceExt;

fn scoped(hub: &EventHub, tenant: &str, expiration: Option<u64>) -> Router {
    let routes = hub
        .router("orders")
        .layer(Extension(StreamScope::new(tenant, expiration)));
    App::new().mount("/api", routes).into_router()
}

fn events() -> Request<Body> {
    Request::get("/api/events").body(Body::empty()).unwrap()
}

#[tokio::test]
async fn room_keys_are_structured_and_subscriptions_release_buffers() {
    let hub = EventHub::default();
    let mut stream = hub.subscribe("a:b", "c");
    let cloned = hub.clone();
    let other = cloned.subscribe("a:b", "c");
    assert_eq!(hub.publish("a", "b:c", json!("not for us")), 0);
    assert_eq!(hub.publish("a:b", "d", json!(10)), 0);
    assert_eq!(cloned.publish("a:b", "c", json!(1)), 2);
    drop(other);
    assert_eq!(&*stream.recv().await.unwrap(), "1");
    for number in 0..65 {
        assert_eq!(hub.publish("a:b", "c", json!(number)), 1);
    }
    assert!(matches!(stream.recv().await, Err(RecvError::Lagged(1))));
    drop(stream);
    assert_eq!(hub.publish("a:b", "c", json!(42)), 0);
}

#[tokio::test]
async fn feed_requires_live_scope_and_exact_origin() {
    let hub = EventHub::default();
    for route in [
        Router::new().nest("/api", hub.router("orders")),
        scoped(&hub, "", None),
        scoped(&hub, "a", Some(1)),
    ] {
        let request = events();
        let res = route.oneshot(request).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    }

    for origin in [
        "*",
        "null",
        "http://localhost/",
        "https://*.example.org",
        "https://user@example.org",
    ] {
        assert!(hub.clone().allow_origin(origin).is_err());
    }
    let origin = "https://app.example.org";
    let mut req = events();
    req.headers_mut()
        .insert(header::ORIGIN, origin.parse().unwrap());
    assert!(!hub.accepts_origin(req.headers()));
    let hub = hub.allow_origin(origin).unwrap();
    assert!(hub.accepts_origin(req.headers()));
    req.headers_mut()
        .append(header::ORIGIN, origin.parse().unwrap());
    let res = scoped(&hub, "a", None).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn sse_json_escaping_and_lag_requires_resync() {
    let hub = EventHub::default();
    let response = scoped(&hub, "a", None).oneshot(events()).await.unwrap();
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    assert_eq!(response.headers()["x-accel-buffering"], "no");
    let mut stream = response.into_body().into_data_stream();
    assert_eq!(stream.next().await.unwrap().unwrap(), ": ready\n\n");
    assert_eq!(hub.publish("b", "orders", json!("wrong")), 0);
    let value = json!({"nome": "Ana\n\nevent: algo\r\n"});
    assert_eq!(hub.publish("a", "orders", value.clone()), 1);
    assert_eq!(
        stream.next().await.unwrap().unwrap(),
        format!("data: {value}\n\n")
    );
    for _ in 0..65 {
        hub.publish("a", "orders", json!(0));
    }
    assert_eq!(
        stream.next().await.unwrap().unwrap(),
        "event: reset\ndata: {}\n\n"
    );
    assert!(stream.next().await.is_none());
    assert_eq!(hub.publish("a", "orders", json!(0)), 0);
}

async fn serve(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/api/ws", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

#[tokio::test]
async fn websocket_origin_and_read_only_publications() {
    timeout(Duration::from_secs(5), async {
        let hub = EventHub::default().allow_origin("https://app.example.org").unwrap();
        let url = serve(scoped(&hub, "tenant-a", None)).await;
        let mut req = url.clone().into_client_request().unwrap();
        req.headers_mut().insert(header::ORIGIN, "https://other.example.org".parse().unwrap());
        let err = connect_async(req).await.unwrap_err();
        assert!(matches!(err, Error::Http(r) if r.status() == StatusCode::FORBIDDEN));
        let mut req = url.into_client_request().unwrap();
        req.headers_mut().insert(header::ORIGIN, "https://app.example.org".parse().unwrap());
        let (mut socket, _) = connect_async(req).await.unwrap();
        assert_eq!(hub.publish("tenant-b", "orders", json!(2)), 0);
        assert_eq!(hub.publish("tenant-a", "orders", json!(3)), 1);
        assert_eq!(socket.next().await.unwrap().unwrap().into_text().unwrap(), "3");
        socket.send(Message::Ping(Default::default())).await.unwrap();
        assert!(matches!(socket.next().await, Some(Ok(Message::Pong(_)))));
        socket.send(Message::Text("illegal".into())).await.unwrap();
        assert!(matches!(socket.next().await, Some(Ok(Message::Close(Some(frame)))) if frame.code == CloseCode::Policy));
    }).await.unwrap();
}

#[tokio::test]
async fn token_expiration_ends_open_streams_even_without_traffic() {
    let hub = EventHub::default();
    let end = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 2;
    let router = scoped(&hub, "x", Some(end));
    let url = serve(router.clone()).await;
    let (mut socket, _) = connect_async(url).await.unwrap();
    let mut sse = router
        .oneshot(events())
        .await
        .unwrap()
        .into_body()
        .into_data_stream();
    assert!(sse.next().await.is_some());
    timeout(Duration::from_secs(5), async {
        assert!(sse.next().await.is_none());
        assert!(matches!(socket.next().await, Some(Ok(Message::Close(Some(frame)))) if frame.code == CloseCode::Policy));
    }).await.unwrap();
}
