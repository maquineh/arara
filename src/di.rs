//! Serviços tipados e controllers. A ordem das camadas de `App` é também a
//! ordem de construção dos serviços de cada requisição.
use crate::{App, Router};
use axum::{
    extract::{FromRequestParts, Request},
    http::{StatusCode, request::Parts},
    response::{IntoResponse, Response},
};
use std::{ops::Deref, sync::Arc};

/// Grupo de rotas com acesso aos serviços da aplicação.
pub trait Controller {
    fn routes(self) -> Router;
}

/// Dependência compartilhada. O extrator e seus clones apontam para a mesma
/// instância durante a requisição, mesmo se `T` não implementar `Clone`.
pub struct Inject<T: ?Sized>(pub Arc<T>);

impl<T> Inject<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(value))
    }
}

impl<T: ?Sized> Clone for Inject<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: ?Sized> Deref for Inject<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: ?Sized + Send + Sync + 'static, S: Send + Sync> FromRequestParts<S> for Inject<T> {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        parts.extensions.get::<Self>().cloned().ok_or_else(|| {
            tracing::error!(
                service = std::any::type_name::<T>(),
                "serviço não registrado"
            );
            (StatusCode::INTERNAL_SERVER_ERROR, "serviço indisponível").into_response()
        })
    }
}

impl App {
    /// Registra uma única instância, compartilhada por todas as requisições.
    pub fn service<T: Send + Sync + 'static>(self, value: T) -> Self {
        self.shared(Arc::new(value))
    }

    /// Registra um `Arc` existente, inclusive um objeto de trait.
    pub fn shared<T: ?Sized + Send + Sync + 'static>(self, value: Arc<T>) -> Self {
        self.before(move |mut req| {
            req.extensions_mut().insert(Inject(value.clone()));
            std::future::ready(Ok(req))
        })
    }

    /// Cria uma instância por requisição a partir das camadas anteriores.
    /// O erro da fábrica interrompe a requisição antes do controller.
    pub fn scoped<T, F>(self, factory: F) -> Self
    where
        T: Send + Sync + 'static,
        F: Fn(&Request) -> Result<T, StatusCode> + Clone + Send + Sync + 'static,
    {
        self.before(move |mut req| {
            let result = factory(&req)
                .map(|value| {
                    req.extensions_mut().insert(Inject::new(value));
                    req
                })
                .map_err(IntoResponse::into_response);
            std::future::ready(result)
        })
    }

    pub fn controller(self, controller: impl Controller) -> Self {
        self.merge(controller.routes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, routing::get};
    use std::sync::atomic::{AtomicU32, Ordering};
    use tower::ServiceExt;

    struct Counter(AtomicU32);
    struct Sequence(u32);
    struct Requests;
    impl Controller for Requests {
        fn routes(self) -> Router {
            Router::new().route(
                "/seq",
                get(|a: Inject<Sequence>, b: Inject<Sequence>| async move {
                    assert!(Arc::ptr_eq(&a.0, &b.0));
                    a.0.as_ref().0.to_string()
                }),
            )
        }
    }
    #[tokio::test]
    async fn singleton_and_scoped_instances_are_distinct() {
        let router = App::new()
            .controller(Requests)
            .service(Counter(AtomicU32::new(1)))
            .scoped(|req| {
                let counter = req
                    .extensions()
                    .get::<Inject<Counter>>()
                    .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
                Ok(Sequence(
                    counter.0.as_ref().0.fetch_add(1, Ordering::SeqCst),
                ))
            })
            .into_router();
        for n in 1..=3 {
            let req = Request::get("/seq").body(Body::empty()).unwrap();
            let res = router.clone().oneshot(req).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(
                axum::body::to_bytes(res.into_body(), 64).await.unwrap(),
                n.to_string()
            );
        }
    }

    #[tokio::test]
    async fn missing_dependency_or_rejected_factory_does_not_run_handler() {
        let make = || Request::get("/seq").body(Body::empty()).unwrap();
        let app = App::new().controller(Requests).into_router();
        assert_eq!(app.oneshot(make()).await.unwrap().status(), 500);
        let app = App::new()
            .scoped(|_| Err::<Sequence, _>(StatusCode::FORBIDDEN))
            .controller(Requests)
            .into_router();
        assert_eq!(app.oneshot(make()).await.unwrap().status(), 403);
    }
}
