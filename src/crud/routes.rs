use super::{
    Crud, CrudService,
    access::{self, Context, Runtime},
};
use crate::{Controller, Inject, cache::Lookup, orm::Error, validation::Validated};
use axum::{
    Extension, Json, Router,
    extract::{
        Path, Query,
        rejection::{PathRejection, QueryRejection},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{future::Future, marker::PhantomData, sync::Arc};

struct CrudController<M> {
    runtime: Arc<Runtime>,
    model: PhantomData<M>,
}

pub(super) fn controller<M: Crud>(runtime: Arc<Runtime>) -> Router {
    CrudController::<M> {
        runtime,
        model: PhantomData,
    }
    .routes()
}

impl<M: Crud> Controller for CrudController<M> {
    fn routes(self) -> Router {
        let path = M::RESOURCE.path;
        let router = Router::new()
            .route(path, get(list::<M>).post(create::<M>))
            .route(
                &format!("{path}/{{id}}"),
                get(one::<M>).put(update::<M>).delete(remove::<M>),
            );
        access::protect(router, path, self.runtime)
    }
}

type Api<T> = Result<T, Failure>;
enum Failure {
    BadQuery,
    InvalidPage,
    InvalidId,
    NotFound,
    #[cfg(any(feature = "postgres", feature = "oracle"))]
    Conflict,
    Internal,
}

impl From<Error> for Failure {
    fn from(err: Error) -> Self {
        match err {
            Error::NotFound => Self::NotFound,
            #[cfg(feature = "postgres")]
            Error::Db(crate::orm::db::DbError::Postgres {
                sqlstate: Some(code),
            }) if matches!(code.as_str(), "23503" | "23505") => Self::Conflict,
            #[cfg(feature = "oracle")]
            Error::Db(crate::orm::db::DbError::Oracle {
                oci: Some(1 | 2291 | 2292),
                ..
            }) => Self::Conflict,
            _ => Self::Internal,
        }
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::BadQuery => (StatusCode::BAD_REQUEST, "parâmetros inválidos"),
            Self::InvalidPage => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "use page a partir de 1 e per_page de 1 a 100",
            ),
            Self::InvalidId => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "id deve ser um inteiro positivo",
            ),
            Self::NotFound => (StatusCode::NOT_FOUND, "registro não encontrado"),
            #[cfg(any(feature = "postgres", feature = "oracle"))]
            Self::Conflict => (StatusCode::CONFLICT, "conflito de integridade"),
            Self::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "falha de persistência"),
        };
        (status, Json(json!({"erro":message}))).into_response()
    }
}

fn id_from(path: Result<Path<i64>, PathRejection>) -> Api<i64> {
    match path {
        Ok(Path(id)) if id > 0 => Ok(id),
        _ => Err(Failure::InvalidId),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pagination {
    page: Option<u32>,
    per_page: Option<u32>,
}

impl Pagination {
    fn bounds(self) -> Api<(u64, u64)> {
        let page = self.page.unwrap_or(1);
        let size = self.per_page.unwrap_or(20);
        if page == 0 || !(1..=100).contains(&size) {
            return Err(Failure::InvalidPage);
        }
        Ok((page.into(), size.into()))
    }
}

impl Context {
    async fn read(&self, key: String, load: impl Future<Output = Api<Value>>) -> Api<Response> {
        let reply =
            |state: &'static str, value| ([("x-arara-cache", state)], Json(value)).into_response();
        if let Some(cache) = &self.cache {
            match cache.lookup(&self.resource, &self.scope, &key).await {
                Ok(Lookup::Hit(value)) => return Ok(reply("HIT", value)),
                Ok(Lookup::Miss(ticket)) => {
                    let value = load.await?;
                    let state = if cache.store(ticket, &value).await.is_ok() {
                        "MISS"
                    } else {
                        "BYPASS"
                    };
                    return Ok(reply(state, value));
                }
                Err(_) => tracing::warn!("cache indisponível, consultando o banco"),
            }
        }
        Ok(reply("BYPASS", load.await?))
    }

    async fn committed(&self, event: &str) {
        if let Some(cache) = &self.cache
            && cache.invalidate(&self.resource).await.is_err()
        {
            tracing::warn!("gravação confirmada, invalidação Redis pendente");
        }
        let payload = json!({"resource":self.topic,"event":event});
        if let Some(bus) = &self.bus {
            // O barramento já notifica o hub local, mesmo se o Redis falhar.
            if bus
                .publish(self.tenant.id(), self.topic, payload)
                .await
                .is_err()
            {
                tracing::warn!("gravação confirmada, evento sem confirmação distribuída");
            }
        } else {
            self.hub.publish(self.tenant.id(), self.topic, payload);
        }
    }
}

async fn list<M: Crud>(
    service: Inject<CrudService>,
    Extension(ctx): Extension<Context>,
    query: Result<Query<Pagination>, QueryRejection>,
) -> Api<Response> {
    let Query(args) = query.map_err(|_| Failure::BadQuery)?;
    let (page, size) = args.bounds()?;
    ctx.read(format!("page={page}&per_page={size}"), async {
        let result = service.list::<M>(page, size).await?;
        Ok(json!({
            "items":serde_json::to_value(result.items).map_err(|_| Failure::Internal)?,
            "page":result.page,"per_page":result.per_page,
            "total":result.total,"total_pages":result.total_pages
        }))
    })
    .await
}

async fn one<M: Crud>(
    service: Inject<CrudService>,
    Extension(ctx): Extension<Context>,
    path: Result<Path<i64>, PathRejection>,
) -> Api<Response> {
    let id = id_from(path)?;
    ctx.read(format!("id={id}"), async {
        let item = service.get::<M>(id).await?;
        serde_json::to_value(item).map_err(|_| Failure::Internal)
    })
    .await
}

async fn create<M: Crud>(
    service: Inject<CrudService>,
    Extension(ctx): Extension<Context>,
    Validated(data): Validated<M::Input>,
) -> Api<(StatusCode, Json<M>)> {
    let saved = service.create::<M>(data).await?;
    ctx.committed("created").await;
    Ok((StatusCode::CREATED, Json(saved)))
}

async fn update<M: Crud>(
    service: Inject<CrudService>,
    Extension(ctx): Extension<Context>,
    path: Result<Path<i64>, PathRejection>,
    Validated(data): Validated<M::Input>,
) -> Api<Json<M>> {
    let id = id_from(path)?;
    let item = service.update::<M>(id, data).await?;
    ctx.committed("updated").await;
    Ok(Json(item))
}

async fn remove<M: Crud>(
    service: Inject<CrudService>,
    Extension(ctx): Extension<Context>,
    path: Result<Path<i64>, PathRejection>,
) -> Api<StatusCode> {
    let id = id_from(path)?;
    service.delete::<M>(id).await?;
    ctx.committed("deleted").await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::access::permission;
    use super::*;
    use axum::http::Method;

    #[test]
    fn methods_use_distinct_permissions() {
        assert_eq!(permission(&Method::HEAD), Some("read"));
        assert_eq!(permission(&Method::GET), Some("read"));
        assert_eq!(permission(&Method::PUT), Some("write"));
        assert_eq!(permission(&Method::POST), Some("write"));
        assert_eq!(permission(&Method::DELETE), Some("delete"));
        assert_eq!(permission(&Method::PATCH), None);
    }

    #[test]
    fn page_and_ids_are_bounded() {
        assert!(matches!(
            Pagination {
                page: None,
                per_page: None
            }
            .bounds(),
            Ok((1, 20))
        ));
        for (page, size) in [(0, 1), (1, 0), (2, 101)] {
            assert!(
                Pagination {
                    page: Some(page),
                    per_page: Some(size)
                }
                .bounds()
                .is_err()
            );
        }
        assert!(id_from(Ok(Path(-1))).is_err());
        assert!(id_from(Ok(Path(0))).is_err());
    }
}
