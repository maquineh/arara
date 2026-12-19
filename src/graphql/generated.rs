//! Esquema de leitura sobre os próprios controllers CRUD. A URL nunca
//! corresponde a uma URL de rede nem aceita caminhos informados pelo cliente.
use super::{Graphql, MAX_COMPLEXITY, MAX_DEPTH};
use crate::{
    Router,
    keycloak::Keycloak,
    openapi::{Kind, Resource},
};
use async_graphql::{
    Error, ErrorExtensions, Value,
    dynamic::{
        Field, FieldFuture, FieldValue, InputValue, Object, Scalar, Schema, SchemaError, TypeRef,
    },
};
use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Request, header},
};
use serde_json::Value as Json;
use std::{
    collections::HashSet,
    sync::atomic::{AtomicUsize, Ordering},
};
use tower::ServiceExt;

const MAX_READS: usize = 8;
const MAX_BYTES: usize = 2 * 1024 * 1024;

/// Dados da requisição, nunca incluídos no esquema nem na resposta.
/// Um orçamento por operação limita a amplificação por aliases.
pub(super) struct Access {
    headers: HeaderMap,
    reads: AtomicUsize,
    bytes: AtomicUsize,
}

impl Access {
    pub(super) fn new(source: &HeaderMap) -> Self {
        let mut headers = HeaderMap::new();
        for name in [header::AUTHORIZATION.as_str(), "x-tenant-id"] {
            for value in source.get_all(name) {
                headers.append(name, value.clone());
            }
        }
        Self {
            headers,
            reads: AtomicUsize::new(MAX_READS),
            bytes: AtomicUsize::new(MAX_BYTES),
        }
    }

    fn charge(&self, bytes: usize) -> async_graphql::Result<()> {
        self.bytes
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(bytes)
            })
            .map(|_| ())
            .map_err(|_| Error::new("resultado grande demais"))
    }

    async fn get(&self, routes: Router, path: String) -> async_graphql::Result<Json> {
        if self
            .reads
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .is_err()
        {
            return Err(Error::new("limite de consultas por operação excedido"));
        }
        let mut request = Request::get(path)
            .body(Body::empty())
            .map_err(|_| invalid())?;
        *request.headers_mut() = self.headers.clone();
        let response = routes.oneshot(request).await.expect("Router é infalível");
        let status = response.status();
        if !status.is_success() {
            // Não refletir a mensagem de erro do controller, do ORM ou do banco.
            return Err(Error::new("consulta ao recurso recusada ou indisponível")
                .extend_with(|_, extra| extra.set("status", status.as_u16())));
        }
        let body = to_bytes(response.into_body(), MAX_BYTES)
            .await
            .map_err(|_| invalid())?;
        serde_json::from_slice(&body).map_err(|_| invalid())
    }
}

fn invalid() -> Error {
    Error::new("resposta do recurso inválida")
}

fn field(name: &'static str, key: &'static str, ty: &'static str) -> Field {
    Field::new(name, TypeRef::named_nn(ty), move |ctx| {
        FieldFuture::new(async move {
            let row = ctx.parent_value.try_downcast_ref::<Json>()?;
            let raw = row.get(key).ok_or_else(invalid)?;
            let value = match ty {
                TypeRef::ID | "Long" if raw.is_i64() || raw.is_u64() => {
                    Value::String(raw.to_string())
                }
                TypeRef::BOOLEAN => Value::Boolean(raw.as_bool().ok_or_else(invalid)?),
                TypeRef::STRING => {
                    let text = raw.as_str().ok_or_else(invalid)?;
                    ctx.data::<Access>()?.charge(text.len())?;
                    Value::String(text.into())
                }
                TypeRef::INT => Value::from(raw.as_i64().ok_or_else(invalid)?),
                _ => return Err(invalid()),
            };
            Ok(Some(value))
        })
    })
}

fn page_type(page_name: &str, item_name: &str) -> Object {
    Object::new(page_name)
        .field(field("page", "page", TypeRef::INT))
        .field(field("perPage", "per_page", TypeRef::INT))
        .field(field("total", "total", "Long"))
        .field(field("totalPages", "total_pages", "Long"))
        .field(Field::new(
            "items",
            TypeRef::named_nn_list_nn(item_name),
            |ctx| {
                FieldFuture::new(async move {
                    let page = ctx.parent_value.try_downcast_ref::<Json>()?;
                    let rows = page["items"].as_array().ok_or_else(invalid)?;
                    Ok(Some(FieldValue::list(
                        rows.iter().map(|row| FieldValue::borrowed_any(row)),
                    )))
                })
            },
        ))
}

fn positive(value: u64, max: u64) -> async_graphql::Result<u64> {
    (1..=max)
        .contains(&value)
        .then_some(value)
        .ok_or_else(|| Error::new("paginação inválida"))
}

// Em um objeto dinâmico, propagar Err diretamente faria a biblioteca
// omitir a chave. Registre o erro com o alias e mantenha o campo nulo.
fn nullable(
    ctx: &async_graphql::Context<'_>,
    result: async_graphql::Result<Json>,
) -> Option<FieldValue<'static>> {
    match result {
        Ok(row) => Some(FieldValue::owned_any(row)),
        Err(error) => {
            ctx.add_error(ctx.set_error_path(error.into_server_error(ctx.item.pos)));
            None
        }
    }
}

fn collection(routes: Router, path: &'static str, name: &str, page_name: &str) -> Field {
    Field::new(name, TypeRef::named(page_name), move |ctx| {
        let routes = routes.clone();
        FieldFuture::new(async move {
            let result = async {
                let page = positive(ctx.args.try_get("page")?.u64()?, i32::MAX as u64)?;
                let size = positive(ctx.args.try_get("perPage")?.u64()?, 100)?;
                let target = format!("{path}?page={page}&per_page={size}");
                ctx.data::<Access>()?.get(routes, target).await
            }
            .await;
            Ok(nullable(&ctx, result))
        })
    })
    .argument(InputValue::new("page", TypeRef::named_nn(TypeRef::INT)).default_value(1))
    .argument(InputValue::new("perPage", TypeRef::named_nn(TypeRef::INT)).default_value(20))
}

fn by_id(routes: Router, path: &'static str, name: &str, item_name: &str) -> Field {
    Field::new(name, TypeRef::named(item_name), move |ctx| {
        let routes = routes.clone();
        FieldFuture::new(async move {
            let result = async {
                let id = ctx.args.try_get("id")?;
                let id = id
                    .i64()
                    .ok()
                    .or_else(|| id.string().ok()?.parse().ok())
                    .filter(|n| *n > 0)
                    .ok_or_else(|| Error::new("id inválido"))?;
                ctx.data::<Access>()?
                    .get(routes, format!("{path}/{id}"))
                    .await
            }
            .await;
            Ok(nullable(&ctx, result))
        })
    })
    .argument(InputValue::new("id", TypeRef::named_nn(TypeRef::ID)))
}

fn identifier(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Gera um esquema de leitura com os recursos registrados. Passe apenas o
/// roteador dos controllers CRUD, com os filtros de autorização já aplicados.
/// O autenticador valida o token no POST. Cada GET interno volta a verificar
/// o papel, o tenant e a cota. Reserve None para testes locais em loopback.
pub fn crud_router(
    routes: Router,
    resources: &[Resource],
    auth: Option<Keycloak>,
) -> Result<Router, SchemaError> {
    let executor = schema(routes, resources)?;
    Ok(Graphql {
        executor,
        auth,
        role: None,
    }
    .router())
}

/// SDL do mesmo esquema usado pelo servidor, sem acesso à rede nem ao banco.
pub fn crud_sdl(resources: &[Resource]) -> Result<String, SchemaError> {
    Ok(schema(Router::new(), resources)?.sdl())
}

fn schema(routes: Router, resources: &[Resource]) -> Result<Schema, SchemaError> {
    let mut builder = Schema::build("Query", None, None)
        .limit_depth(MAX_DEPTH)
        .limit_complexity(MAX_COMPLEXITY)
        .limit_recursive_depth(12)
        .limit_directives(4)
        .disable_suggestions()
        .disable_introspection()
        .register(Scalar::new("Long").description("Inteiro de 64 bits em texto decimal"));
    let mut query = Object::new("Query").field(Field::new(
        "araraVersion",
        TypeRef::named_nn(TypeRef::STRING),
        |_| FieldFuture::from_value(Some(Value::from(env!("CARGO_PKG_VERSION")))),
    ));
    let mut models = HashSet::new();
    let mut roots = HashSet::from(["araraVersion".to_string()]);
    for r in resources {
        let name = r.path.strip_prefix('/').ok_or("rota de recurso inválida")?;
        let lookup = format!("{name}ById");
        if !identifier(name)
            || !identifier(r.name)
            || !models.insert(r.name)
            || !roots.insert(name.to_string())
            || !roots.insert(lookup.clone())
        {
            return Err("nome de recurso GraphQL inválido ou duplicado".into());
        }
        let item = format!("Model{}", r.name);
        let page = format!("Page{}", r.name);
        let mut model = Object::new(&item).field(field("id", "id", TypeRef::ID));
        let mut fields = HashSet::from(["id"]);
        for spec in r.fields {
            if !identifier(spec.name) || !fields.insert(spec.name) {
                return Err("campo GraphQL inválido ou duplicado".into());
            }
            let ty = match spec.kind {
                Kind::Boolean => TypeRef::BOOLEAN,
                Kind::Text { .. } => TypeRef::STRING,
                Kind::Integer { .. } => "Long",
            };
            model = model.field(field(spec.name, spec.name, ty));
        }
        builder = builder.register(model).register(page_type(&page, &item));
        query = query
            .field(collection(routes.clone(), r.path, name, &page))
            .field(by_id(routes.clone(), r.path, &lookup, &item));
    }
    builder.register(query).finish()
}
