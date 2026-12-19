//! Eventos por tenant e tópico via WebSocket ou Server-Sent Events.
//!
//! O hub faz broadcast **neste processo**. Use uma ponte de mensageria para
//! distribuir eventos entre réplicas. Assinantes atrasados devem reler a API.
//!
//! ```
//! use arara::{App, axum::Extension, realtime::{EventHub, StreamScope}};
//!
//! let hub = EventHub::default();
//! // Em uma rota protegida, crie o escopo no middleware após verificar a sessão.
//! let local = hub.router("relogio")
//!     .layer(Extension(StreamScope::new("demo", None)));
//! let app = App::new().mount("/hora", local);
//! hub.publish("demo", "relogio", serde_json::json!({"segundo": 42}));
//! ```

use std::{
    collections::HashMap,
    convert::Infallible,
    env,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Router,
    extract::{
        State,
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::get,
};
use serde_json::Value;
use tokio::{
    sync::broadcast::{self, error::RecvError},
    time::{self, Instant},
};
use url::Url;

const CAPACITY: usize = 64;
const HEARTBEAT: Duration = Duration::from_secs(20);
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// Identidade de uma assinatura já autorizada. A expiração é o `exp` do
/// access token, em segundos desde a época Unix. O tópico vem da rota.
#[derive(Clone)]
pub struct StreamScope {
    tenant: Arc<str>,
    expires_at: Option<u64>,
}

impl StreamScope {
    pub fn new(tenant: &str, expires_at: Option<u64>) -> Self {
        Self {
            tenant: tenant.into(),
            expires_at,
        }
    }

    fn remaining(&self) -> Option<Duration> {
        self.expires_at.map(|exp| {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            Duration::from_secs(exp).saturating_sub(now)
        })
    }

    async fn expired(&self) {
        while let Some(remaining) = self.remaining() {
            if remaining.is_zero() {
                return;
            }
            // Evita o estouro de Instant com timestamps muito distantes.
            time::sleep(remaining.min(Duration::from_secs(3_600))).await;
        }
        std::future::pending::<()>().await;
    }
}

type Topic = (Arc<str>, Arc<str>);
type Rooms = Arc<Mutex<HashMap<Topic, Room>>>;

struct Room {
    tx: broadcast::Sender<Arc<str>>,
    listeners: usize,
}

/// Assinatura local de um par (tenant, tópico). Ao soltar a última
/// assinatura o hub libera também o buffer desse par.
pub struct Subscription {
    rooms: Rooms,
    topic: Topic,
    rx: broadcast::Receiver<Arc<str>>,
}

impl Subscription {
    /// Recebe JSON serializado. Um `RecvError::Lagged` sinaliza perda de eventos.
    pub async fn recv(&mut self) -> Result<Arc<str>, RecvError> {
        self.rx.recv().await
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut rooms = self.rooms.lock().unwrap();
        if let Some(room) = rooms.get_mut(&self.topic) {
            room.listeners -= 1;
            if room.listeners == 0 {
                rooms.remove(&self.topic);
            }
        }
    }
}

/// Clones compartilham os eventos, separados pelo par (tenant, tópico).
/// Só clientes sem cabeçalho `Origin` são aceitos até configurar uma origem.
#[derive(Clone, Default)]
pub struct EventHub {
    rooms: Rooms,
    origin: Option<Arc<str>>,
}

#[derive(Debug, thiserror::Error)]
#[error("ARARA_STREAM_ORIGIN deve ser uma origem HTTP(S) exata sem barra final")]
pub struct InvalidOrigin;

impl EventHub {
    /// Define a origem permitida a partir de `ARARA_STREAM_ORIGIN`, se presente.
    pub fn from_env() -> Result<Self, InvalidOrigin> {
        match env::var("ARARA_STREAM_ORIGIN") {
            Ok(origin) => Self::default().allow_origin(&origin),
            Err(env::VarError::NotPresent) => Ok(Self::default()),
            Err(_) => Err(InvalidOrigin),
        }
    }

    /// Autoriza uma origem de navegador exata. Não habilita CORS por si só.
    pub fn allow_origin(mut self, origin: &str) -> Result<Self, InvalidOrigin> {
        let parsed = Url::parse(origin).map_err(|_| InvalidOrigin)?;
        if !matches!(parsed.scheme(), "http" | "https")
            || origin.contains('*')
            || parsed.origin().ascii_serialization() != origin
        {
            return Err(InvalidOrigin);
        }
        self.origin = Some(origin.into());
        Ok(self)
    }

    /// Verifica também origens nulas ou duplicadas. A verificação de origem
    /// é independente da autenticação e pode ser usada em handlers próprios.
    pub fn accepts_origin(&self, headers: &HeaderMap) -> bool {
        let mut origins = headers.get_all(header::ORIGIN).iter();
        match origins.next() {
            None => true,
            Some(value) => {
                origins.next().is_none()
                    && self
                        .origin
                        .as_deref()
                        .is_some_and(|s| value.as_bytes() == s.as_bytes())
            }
        }
    }

    /// Registra um assinante de servidor, sem recuperar eventos anteriores.
    pub fn subscribe(&self, tenant: &str, topic: &str) -> Subscription {
        let key: Topic = (tenant.into(), topic.into());
        let mut rooms = self.rooms.lock().unwrap();
        let room = rooms.entry(key.clone()).or_insert_with(|| Room {
            tx: broadcast::channel(CAPACITY).0,
            listeners: 0,
        });
        room.listeners += 1;
        Subscription {
            rooms: self.rooms.clone(),
            topic: key,
            rx: room.tx.subscribe(),
        }
    }

    /// Publica um evento e devolve o número de receptores inscritos.
    /// Não confirma a entrega e não armazena mensagens sem assinantes.
    pub fn publish(&self, tenant: &str, topic: &str, data: Value) -> usize {
        let key: Topic = (tenant.into(), topic.into());
        let sender = self
            .rooms
            .lock()
            .unwrap()
            .get(&key)
            .map(|room| room.tx.clone());
        sender.map_or(0, |tx| tx.send(data.to_string().into()).unwrap_or(0))
    }

    /// Rotas GET `/ws` e `/events` de leitura. Um middleware deve injetar
    /// `Extension<StreamScope>` com o tenant autorizado e a expiração.
    pub fn router(&self, topic: &str) -> Router {
        Router::new()
            .route("/events", get(events))
            .route("/ws", get(websocket))
            .with_state(Feed {
                hub: self.clone(),
                topic: topic.into(),
            })
    }
}

#[derive(Clone)]
struct Feed {
    hub: EventHub,
    topic: Arc<str>,
}

impl Feed {
    fn open(
        &self,
        headers: &HeaderMap,
        scope: Option<Extension<StreamScope>>,
    ) -> Result<(StreamScope, Subscription), StatusCode> {
        if !self.hub.accepts_origin(headers) {
            return Err(StatusCode::FORBIDDEN);
        }
        let Extension(scope) = scope.ok_or(StatusCode::UNAUTHORIZED)?;
        if scope.tenant.trim().is_empty() || scope.remaining() == Some(Duration::ZERO) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let subscription = self.hub.subscribe(&scope.tenant, &self.topic);
        Ok((scope, subscription))
    }
}

async fn events(
    State(feed): State<Feed>,
    headers: HeaderMap,
    scope: Option<Extension<StreamScope>>,
) -> Result<Response, StatusCode> {
    let (scope, mut sub) = feed.open(&headers, scope)?;
    let stream = async_stream::stream! {
        yield Ok::<_, Infallible>(Event::default().comment("ready"));
        let deadline = scope.expired();
        tokio::pin!(deadline);
        loop {
            let event = tokio::select! {
                biased;
                _ = &mut deadline => break,
                event = sub.recv() => event,
            };
            match event {
                Ok(data) => yield Ok(Event::default().data(data)),
                Err(RecvError::Lagged(_)) => {
                    yield Ok(Event::default().event("reset").data("{}"));
                    break;
                }
                Err(RecvError::Closed) => break,
            }
        }
    };
    let mut response = Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(HEARTBEAT))
        .into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, no-store"),
    );
    headers.insert("x-accel-buffering", header::HeaderValue::from_static("no"));
    Ok(response)
}

async fn websocket(
    State(feed): State<Feed>,
    headers: HeaderMap,
    scope: Option<Extension<StreamScope>>,
    upgrade: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    let (scope, sub) = feed.open(&headers, scope)?;
    Ok(upgrade
        .max_frame_size(4096)
        .max_message_size(4096)
        .on_upgrade(move |socket| serve_socket(socket, scope, sub)))
}

fn close(code: u16, reason: &'static str) -> Message {
    Message::Close(Some(CloseFrame {
        code,
        reason: reason.into(),
    }))
}

async fn serve_socket(mut socket: WebSocket, scope: StreamScope, mut sub: Subscription) {
    let deadline = scope.expired();
    tokio::pin!(deadline);
    let mut tick = time::interval_at(Instant::now() + HEARTBEAT, HEARTBEAT);
    tick.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    let mut waiting = false;
    loop {
        let output = tokio::select! {
            biased;
            _ = &mut deadline => close(1008, "expired"),
            _ = tick.tick() => {
                if waiting {
                    close(1001, "timeout")
                } else {
                    waiting = true;
                    Message::Ping(Default::default())
                }
            }
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Pong(_))) => { waiting = false; continue; }
                Some(Ok(Message::Ping(_))) => continue,
                Some(Ok(Message::Text(_) | Message::Binary(_))) => close(1008, "read only"),
                _ => break,
            },
            event = sub.recv() => match event {
                Ok(json) => Message::Text(json.as_ref().into()),
                Err(RecvError::Lagged(_)) => close(1013, "resync"),
                Err(RecvError::Closed) => close(1001, "shutdown"),
            },
        };
        let closing = matches!(output, Message::Close(_));
        if !matches!(
            time::timeout(SEND_TIMEOUT, socket.send(output)).await,
            Ok(Ok(()))
        ) || closing
        {
            break;
        }
    }
}
