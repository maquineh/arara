//! Arara ORM. Um modelo, dois dialetos SQL, sem dependência de servidor HTTP.
//! A API de consulta usa valores parametrizados e identificadores do modelo.
#![forbid(unsafe_code)]
pub mod automigrate;
pub mod cascade;
mod database;
mod hooks;
mod preload;
#[cfg(feature = "telemetry")]
pub mod telemetry;
pub use hooks::{HookSet, Hooks};
pub use preload::Preload;
pub mod migration;
mod model;
#[cfg(feature = "oracle")]
mod ora;
#[cfg(feature = "postgres")]
mod pg;
mod query;
mod schema;
pub use schema::Schema;
pub mod relation;

pub use arara_db as db;
pub use arara_orm_derive::Model;
pub use chrono::NaiveDateTime;
pub use database::{Database, Executor, Transaction};
pub use model::{Column, Field, Kind, Model, Outcome, Statement, Value};
pub use query::*;
pub use rust_decimal::Decimal;
pub use serde_json::Value as Json;
pub use uuid::Uuid;

pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error(transparent)]
    Db(#[from] arara_db::DbError),
    #[error("a linha não corresponde ao mapeamento")]
    Decode,
    #[error("consulta inválida: {0}")]
    Invalid(&'static str),
    #[error("relacionamento inválido: {0}")]
    Relation(&'static str),
    #[error("erro de migração: {0}")]
    Migration(String),
    #[error("registro não encontrado")]
    NotFound,
    #[error("operação em massa exige filtro ou allow_all()")]
    MissingFilter,
    #[error("transação encerrada ou marcada para rollback")]
    RollbackOnly,
    #[error("falha ao reverter a operação ({operation}): {rollback}")]
    Rollback {
        operation: Box<Error>,
        rollback: Box<Error>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Postgres,
    Oracle,
}
impl Dialect {
    pub fn placeholder(self, position: usize) -> String {
        match self {
            Self::Postgres => format!("${position}"),
            Self::Oracle => format!(":{position}"),
        }
    }
}
