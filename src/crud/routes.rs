use super::{Crud, Database, Keycloak, RedisCache, Router};
use crate::{cache::Lookup, orm::Error, validation::Validated};
use axum::{
    Extension, Json,
    extract::{
        Path, Query, Request,
        rejection::{PathRejection, QueryRejection},
    },
    http::{Method, StatusCode, header},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{future::Future, sync::Arc};

pub(super) fn router<M: Crud>() -> Router {
    let path = M::RESOURCE.path;
    Router::new()
        .route(path, get(list::<M>).post(create::<M>))
        .route(
            &format!("{path}/{{id}}"),
            get(one::<M>).put(update::<M>).delete(remove::<M>),
        )
}

#[derive(Clone)]
struct Context {
    cache: Option<RedisCache>,
    resource: Arc<str>,
    scope: String,
}

fn permission(method: &Method) -> Option<&'static str> {
    match *method {
        Method::GET | Method::HEAD => Some("read"),
        Method::POST | Method::PUT => Some("write"),
        Method::DELETE => Some("delete"),
        _ => None,
    }
}

// O filtro é local a cada recurso. Roda antes da extração do corpo e do Redis,
// inclusive quando Axum usa o handler de GET para responder a HEAD.
pub(super) fn protect(
    router: Router,
    title: &str,
    path: &'static str,
    auth: Option<Keycloak>,
    cache: Option<RedisCache>,
) -> Router {
    let resource: Arc<str> = format!("{title}:{path}").into();
    router.route_layer(from_fn(move |mut req: Request, next: Next| {
        let auth = auth.clone();
        let cache = cache.clone();
        let resource = resource.clone();
        async move {
            let Some(action) = permission(req.method()) else {
                return StatusCode::METHOD_NOT_ALLOWED.into_response();
            };
            let scope = if let Some(auth) = auth {
                let role = format!("{}:{action}", path.trim_start_matches('/'));
                match auth.authorize_client(req.headers(), &role).await {
                    Ok(user) => {
                        let key = format!("{}\0{}", user.issuer, user.sub);
                        req.extensions_mut().insert(user);
                        key
                    }
                    Err(err) => return err.into_response(),
                }
            } else {
                "local".to_owned()
            };
            req.extensions_mut().insert(Context {
                cache,
                resource,
                scope,
            });
            let mut response = next.run(req).await;
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("private, no-store"),
            );
            response
        }
    }))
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

    async fn invalidate(&self) {
        if let Some(cache) = &self.cache
            && cache.invalidate(&self.resource).await.is_err()
        {
            tracing::warn!("gravação confirmada, invalidação Redis pendente");
        }
    }

    async fn changed(&self, rows: u64) -> Api<()> {
        match rows {
            0 => Err(Failure::NotFound),
            1 => {
                self.invalidate().await;
                Ok(())
            }
            _ => Err(Failure::Internal),
        }
    }
}

async fn list<M: Crud>(
    Extension(db): Extension<Database>,
    Extension(ctx): Extension<Context>,
    query: Result<Query<Pagination>, QueryRejection>,
) -> Api<Response> {
    let Query(args) = query.map_err(|_| Failure::BadQuery)?;
    let (page, size) = args.bounds()?;
    ctx.read(format!("page={page}&per_page={size}"), async {
        let result = db.model::<M>().order_by("id").paginate(page, size).await?;
        Ok(json!({
            "items":serde_json::to_value(result.items).map_err(|_| Failure::Internal)?,
            "page":result.page,"per_page":result.per_page,
            "total":result.total,"total_pages":result.total_pages
        }))
    })
    .await
}

async fn one<M: Crud>(
    Extension(db): Extension<Database>,
    Extension(ctx): Extension<Context>,
    path: Result<Path<i64>, PathRejection>,
) -> Api<Response> {
    let id = id_from(path)?;
    ctx.read(format!("id={id}"), async {
        let item = db.model::<M>().get(id).await?.ok_or(Failure::NotFound)?;
        serde_json::to_value(item).map_err(|_| Failure::Internal)
    })
    .await
}

async fn create<M: Crud>(
    Extension(db): Extension<Database>,
    Extension(ctx): Extension<Context>,
    Validated(data): Validated<M::Input>,
) -> Api<(StatusCode, Json<M>)> {
    let saved = db.model::<M>().create(&M::from_input(0, data)).await?;
    ctx.invalidate().await;
    Ok((StatusCode::CREATED, Json(saved)))
}

async fn update<M: Crud>(
    Extension(db): Extension<Database>,
    Extension(ctx): Extension<Context>,
    path: Result<Path<i64>, PathRejection>,
    Validated(data): Validated<M::Input>,
) -> Api<Json<M>> {
    let id = id_from(path)?;
    let item = M::from_input(id, data);
    ctx.changed(db.model::<M>().save(&item).await?).await?;
    Ok(Json(item))
}

async fn remove<M: Crud>(
    Extension(db): Extension<Database>,
    Extension(ctx): Extension<Context>,
    path: Result<Path<i64>, PathRejection>,
) -> Api<StatusCode> {
    let id = id_from(path)?;
    ctx.changed(db.model::<M>().filter("id", id).delete().await?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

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
