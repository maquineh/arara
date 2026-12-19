//! Arara. Rotas estilo Sinatra, filtros Tower, sessões OpenID Connect e bancos opcionais.
#![forbid(unsafe_code)]
mod app;
mod di;
pub use app::App;
pub use axum;
pub use axum::{
    Json, Router,
    extract::{Form, Path, Query, State},
    response::{Html, IntoResponse, Redirect},
};
pub use di::{Controller, Inject};
pub use tokio;

#[cfg(feature = "auth")]
pub mod auth;
#[cfg(any(feature = "postgres", feature = "oracle"))]
pub use arara_db as db;
#[cfg(feature = "orm")]
pub use arara_orm as orm;

#[cfg(feature = "redis")]
pub mod cache;
#[cfg(feature = "crud")]
pub mod crud;
#[cfg(feature = "jobs")]
pub mod jobs;
#[cfg(feature = "keycloak")]
pub mod keycloak;
#[cfg(feature = "swagger")]
pub mod openapi;
#[cfg(feature = "redis")]
pub mod rate_limit;
#[cfg(feature = "realtime")]
pub mod realtime;
#[cfg(feature = "crud")]
pub mod tenant;
pub mod validation;

pub use arara_macros::{controller, get, inject, post};
#[cfg(feature = "admin")]
pub mod admin;
#[cfg(feature = "discovery")]
pub mod circuit;
#[cfg(feature = "cron")]
pub mod cron;
#[cfg(feature = "discovery")]
pub mod discovery;
#[cfg(feature = "durable")]
pub mod durable;
#[cfg(feature = "events")]
pub mod events;
#[cfg(feature = "gateway")]
pub mod gateway;
#[cfg(feature = "grpc")]
pub mod grpc;
#[cfg(feature = "observability")]
pub mod observability;
#[cfg(feature = "outbox")]
pub mod outbox;
#[cfg(feature = "saga")]
pub mod saga;

#[cfg(feature = "cqrs")]
pub mod cqrs;
#[cfg(feature = "flags")]
pub mod flags;
#[cfg(feature = "graphql")]
pub mod graphql;
pub mod resilience;

#[cfg(feature = "audit")]
pub mod audit;

#[cfg(feature = "vault")]
pub mod vault;

#[cfg(feature = "portal")]
pub mod portal;
