//! GraphQL sobre HTTP. Use [endpoint] para consultas e mutações tipadas.
//! A integração com CRUD gera um esquema de leitura sob o mesmo RBAC do REST.
use crate::{Router, keycloak::Keycloak};
use async_graphql::{
    EmptySubscription, Executor, ObjectType, Schema, ServerError, Variables,
    parser::types::{ExecutableDocument, Selection},
};
use axum::{
    Json,
    body::to_bytes,
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use serde::Deserialize;
use std::time::Duration;

pub use async_graphql;
#[cfg(feature = "crud")]
mod generated;
#[cfg(feature = "crud")]
pub use generated::{crud_router, crud_sdl};

const MAX_BODY: usize = 64 * 1024;
const MAX_DEPTH: usize = 8;
const MAX_COMPLEXITY: usize = 64;
const DEADLINE: Duration = Duration::from_secs(8);

/// Cria um endpoint para consultas e mutações, com introspecção desabilitada.
/// Para servir apenas consultas, passe [async_graphql::EmptyMutation].
/// O endpoint é público até uma chamada a [Graphql::require_client_role].
pub fn endpoint<Q, M>(query: Q, mutation: M) -> Graphql<Schema<Q, M, EmptySubscription>>
where
    Q: ObjectType + 'static,
    M: ObjectType + 'static,
{
    let executor = Schema::build(query, mutation, EmptySubscription)
        .limit_depth(MAX_DEPTH)
        .limit_complexity(MAX_COMPLEXITY)
        .limit_recursive_depth(12)
        .limit_directives(4)
        .disable_suggestions()
        .disable_introspection()
        .finish();
    Graphql {
        executor,
        auth: None,
        role: None,
    }
}

/// Servidor de uma operação por POST. A autenticação ocorre antes da leitura
/// do corpo. O principal autenticado fica disponível em Context::data.
#[must_use]
#[derive(Clone)]
pub struct Graphql<E> {
    executor: E,
    auth: Option<Keycloak>,
    role: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Operation {
    query: String,
    variables: Option<Variables>,
    operation_name: Option<String>,
}

// Limite por documento antes da validação do executor. Referências a
// fragmentos contam a cada expansão, mesmo quando protegidas por diretivas.
fn inspect(document: &ExecutableDocument) -> Result<(), ServerError> {
    let mut budget = 256;
    for (_, operation) in document.operations.iter() {
        let mut stack = vec![&operation.node.selection_set.node];
        while let Some(set) = stack.pop() {
            for selection in &set.items {
                if budget == 0 {
                    return Err(ServerError::new(
                        "limite de seleções excedido",
                        Some(selection.pos),
                    ));
                }
                budget -= 1;
                match &selection.node {
                    Selection::Field(field) => {
                        if matches!(field.node.name.node.as_str(), "__schema" | "__type") {
                            return Err(ServerError::new(
                                "introspecção desativada",
                                Some(field.pos),
                            ));
                        }
                        stack.push(&field.node.selection_set.node);
                    }
                    Selection::InlineFragment(f) => stack.push(&f.node.selection_set.node),
                    Selection::FragmentSpread(f) => {
                        if let Some(fragment) = document.fragments.get(&f.node.fragment_name.node) {
                            stack.push(&fragment.node.selection_set.node);
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

impl<E: Executor> Graphql<E> {
    /// Exige o papel de cliente indicado para todas as operações.
    pub fn require_client_role(mut self, keycloak: Keycloak, role: impl Into<String>) -> Self {
        self.auth = Some(keycloak);
        self.role = Some(role.into());
        self
    }

    /// Registra POST /graphql. O corpo deve ser um único objeto JSON.
    pub fn router(self) -> Router {
        Router::new().route(
            "/graphql",
            post(move |req: Request| {
                let api = self.clone();
                async move {
                    let mut response = api.handle(req).await;
                    response.headers_mut().insert(
                        header::CACHE_CONTROL,
                        header::HeaderValue::from_static("no-store"),
                    );
                    response
                }
            }),
        )
    }

    async fn handle(&self, request: Request) -> Response {
        let (parts, body) = request.into_parts();
        let principal = if let Some(keys) = &self.auth {
            let result = match &self.role {
                Some(role) => keys.authorize_client(&parts.headers, role).await,
                None => keys.authenticate(&parts.headers).await,
            };
            match result {
                Ok(principal) => Some(principal),
                Err(error) => return error.into_response(),
            }
        } else {
            None
        };

        let content_type = parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next());
        if !content_type.is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json")) {
            return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
        }
        let Ok(bytes) = to_bytes(body, MAX_BODY).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        let Ok(op) = serde_json::from_slice::<Operation>(&bytes) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let mut input =
            async_graphql::Request::new(op.query).variables(op.variables.unwrap_or_default());
        if let Err(error) = input.parsed_query().and_then(inspect) {
            return Json(async_graphql::Response::from_errors(vec![error])).into_response();
        }
        if let Some(name) = op.operation_name {
            input = input.operation_name(name);
        }
        if let Some(user) = principal {
            input = input.data(user);
        }
        #[cfg(feature = "crud")]
        {
            input = input.data(generated::Access::new(&parts.headers));
        }
        match tokio::time::timeout(DEADLINE, self.executor.execute(input)).await {
            Ok(response) => Json(response).into_response(),
            Err(_) => StatusCode::GATEWAY_TIMEOUT.into_response(),
        }
    }
}
