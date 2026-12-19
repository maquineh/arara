//! Arara. Rotas estilo Sinatra, filtros Tower, sessões OpenID Connect e bancos opcionais.
#![forbid(unsafe_code)]
mod app;
pub use app::App;
pub use axum;
pub use axum::{
    Json, Router,
    extract::{Form, Path, Query, State},
    response::{Html, IntoResponse, Redirect},
};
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
#[cfg(feature = "keycloak")]
pub mod keycloak;
#[cfg(feature = "swagger")]
pub mod openapi;
pub mod validation;
