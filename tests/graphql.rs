#![cfg(feature = "graphql")]

use arara::{
    Router,
    axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode, header},
    },
    graphql::{self, async_graphql},
    keycloak::Keycloak,
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicI32, Ordering},
};
use tower::ServiceExt;

struct Query(Arc<AtomicI32>);
#[async_graphql::Object(crate = "arara::graphql::async_graphql")]
impl Query {
    async fn total(&self) -> i32 {
        self.0.load(Ordering::Relaxed)
    }
}

struct Mutation(Arc<AtomicI32>);
#[async_graphql::Object(crate = "arara::graphql::async_graphql")]
impl Mutation {
    async fn adicionar(&self, n: i32) -> i32 {
        self.0.fetch_add(n, Ordering::Relaxed) + n
    }
}

fn routes() -> Router {
    let value = Arc::new(AtomicI32::new(0));
    graphql::endpoint(Query(value.clone()), Mutation(value)).router()
}

async fn post(routes: &Router, status: StatusCode, op: Value) -> Value {
    let request = Request::post("/graphql")
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header("x-tenant-id", "acme")
        .header(header::COOKIE, "private=1")
        .header("x-forwarded-for", "192.0.2.1")
        .body(Body::from(op.to_string()))
        .unwrap();
    let response = routes.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), status);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    if status != StatusCode::OK {
        return Value::Null;
    }
    let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    serde_json::from_slice(&body).unwrap()
}

async fn query(routes: &Router, text: &str) -> Value {
    post(routes, StatusCode::OK, json!({"query":text})).await
}

#[tokio::test]
async fn typed_mutations_queries_variables_and_operation_selection() {
    let api = routes();
    let op = json!({"query":"query Ler { total } mutation Gravar($n:Int!){adicionar(n:$n)}","operationName":"Gravar","variables":{"n":7}});
    assert_eq!(
        post(&api, StatusCode::OK, op).await["data"],
        json!({"adicionar":7})
    );
    assert_eq!(query(&api, "{ t: total }").await["data"], json!({"t":7}));
    assert!(query(&api, "mutation { adicionar(n:\"X\") }").await["errors"].is_array());
    assert_eq!(query(&api, "{ total }").await["data"]["total"], 7);
    assert_eq!(
        query(&api, "{...F} fragment F on Query {total}").await["data"]["total"],
        7
    );
}

#[tokio::test]
async fn rejects_batches_introspection_complex_operations_and_invalid_payloads() {
    let api = routes();
    for op in [
        json!([{"query":"{total}"}]),
        json!({"query":1}),
        json!({"query":"{total}","extensions":{}}),
    ] {
        post(&api, StatusCode::BAD_REQUEST, op).await;
    }
    let text = "x".repeat(65536);
    post(&api, StatusCode::PAYLOAD_TOO_LARGE, json!({"query":text})).await;
    let response = api
        .clone()
        .oneshot(Request::post("/graphql").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let response = api
        .clone()
        .oneshot(Request::get("/graphql").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    let complex = (1..=65).map(|i| format!("a{i}:total ")).collect::<String>();
    for text in [
        "{__schema {types {name}}}",
        "{...F} fragment F on Query { ...F }",
        "{...F} fragment F on Query {a:__type(name:\"Query\"){name}}",
        "{ missing }",
        "{",
        &format!("{{{complex}}}"),
    ] {
        assert!(query(&api, text).await["errors"].is_array(), "{text}");
    }
}

#[tokio::test]
async fn keycloak_gate_precedes_body_and_schema_validation() {
    let keycloak = Keycloak::new("http://127.0.0.1:1/realms/test", "loja", "loja").unwrap();
    let api = graphql::endpoint(Query(Default::default()), async_graphql::EmptyMutation)
        .require_client_role(keycloak, "estoque:read")
        .router();
    post(&api, StatusCode::UNAUTHORIZED, json!([])).await;
}

#[cfg(feature = "crud")]
mod generated {
    use super::*;
    use arara::{
        Json,
        axum::{extract::Request as HttpRequest, routing::get},
        openapi::{Field, Kind, Resource},
    };
    const PRODUCT: Resource = Resource {
        path: "/produtos",
        name: "Produto",
        fields: &[
            Field {
                name: "nome",
                kind: Kind::Text {
                    min: 1,
                    max: 24,
                    email: false,
                },
            },
            Field {
                name: "ativo",
                kind: Kind::Boolean,
            },
            Field {
                name: "preco",
                kind: Kind::Integer {
                    min: 0,
                    max: i64::MAX,
                },
            },
        ],
    };

    fn product() -> Value {
        json!({"id":42,"nome":"Café","ativo":true,"preco":i64::MAX,"segredo":"interno"})
    }

    #[tokio::test]
    async fn projects_only_registered_fields_and_reuses_the_selected_route() {
        let crud = Router::new().route("/produtos",get(|req:HttpRequest| async move {
            assert_eq!(req.uri().query(),Some("page=1&per_page=20"));
            assert_eq!(&req.headers()["x-tenant-id"], "acme");
            assert!(!req.headers().contains_key("x-forwarded-for"));
            assert!(!req.headers().contains_key(header::COOKIE));
            Json(json!({"items":[product()],"total":1,"page":1,"per_page":20,"total_pages":1}))
        })).route("/produtos/42",get(|| async {Json(product())}));
        let api = graphql::crud_router(crud, &[PRODUCT], None).unwrap();
        let op = json!({"query":"query Catalogo($id:ID!) { produtos {items{id nome ativo preco} total page perPage totalPages} um:produtosById(id:$id){nome} }","variables":{"id":"42"}});
        let result = post(&api, StatusCode::OK, op).await;
        assert_eq!(
            result["data"],
            json!({"produtos":{"items":[{"id":"42","nome":"Café","ativo":true,"preco":i64::MAX.to_string()}],"total":"1","page":1,"perPage":20,"totalPages":"1"},"um":{"nome":"Café"}}),
            "{result}"
        );
        for text in [
            "{produtos {items {segredo}}}",
            "{produtosById(id:\"../admin\"){id}}",
            "{produtos(perPage:101) {total}}",
            "mutation { produtos {total}}",
        ] {
            assert!(query(&api, text).await["errors"].is_array(), "{text}");
        }
    }

    #[tokio::test]
    async fn short_circuits_excessive_reads_and_drops_error_details() {
        let count = Arc::new(AtomicI32::new(0));
        let observed = count.clone();
        let crud = Router::new().route(
            "/produtos",
            get(move || {
                observed.fetch_add(1, Ordering::Relaxed);
                async { (StatusCode::FORBIDDEN, "detalhe privado") }
            }),
        );
        let api = graphql::crud_router(crud, &[PRODUCT], None).unwrap();
        let result = query(&api, "{produtos {total}}").await;
        assert_eq!(result["errors"][0]["extensions"]["status"], 403, "{result}");
        assert!(!result.to_string().contains("privado"));
        count.store(0, Ordering::Relaxed);
        let aliases = (0..9)
            .map(|i| format!("p{i}:produtos {{ total }} "))
            .collect::<String>();
        let result = query(&api, &format!("{{{aliases}}}")).await;
        assert!(result["errors"].is_array());
        assert_eq!(count.load(Ordering::Relaxed), 8);
    }

    #[tokio::test]
    async fn forbidden_sibling_does_not_expose_data_or_discard_authorized_fields() {
        let crud = Router::new()
            .route("/produtos", get(|| async { Json(json!({"total":9})) }))
            .route(
                "/clientes",
                get(|| async { (StatusCode::FORBIDDEN, "privado") }),
            );
        let other = Resource {
            name: "Cliente",
            path: "/clientes",
            ..PRODUCT
        };
        let api = graphql::crud_router(crud, &[PRODUCT, other], None).unwrap();
        let mixed = query(&api, "{produtos{total} clientes{total}}").await;
        assert_eq!(mixed["errors"][0]["extensions"]["status"], 403, "{mixed}");
        assert_eq!(mixed["data"]["produtos"]["total"], "9", "{mixed}");
        assert_eq!(mixed["data"].get("clientes"), Some(&Value::Null));
        assert_eq!(mixed["errors"][0]["path"], json!(["clientes"]));
        let aliased = query(&api, r#"{ficha:clientesById(id:"1"){id}}"#).await;
        assert_eq!(aliased["data"].get("ficha"), Some(&Value::Null));
        assert_eq!(aliased["errors"][0]["path"], json!(["ficha"]));
        assert!(!mixed.to_string().contains("privado"));
        let api = graphql::crud_router(Router::new(), &[], None).unwrap();
        let version = query(&api, "{araraVersion}").await;
        assert_eq!(version["data"]["araraVersion"], env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn rejects_path_and_field_collisions_without_panicking() {
        for spec in [
            Resource {
                path: "/admin/users",
                ..PRODUCT
            },
            Resource {
                path: "/__schema",
                ..PRODUCT
            },
            Resource {
                fields: &[Field {
                    name: "id",
                    kind: Kind::Boolean,
                }],
                ..PRODUCT
            },
        ] {
            assert!(graphql::crud_router(Router::new(), &[spec], None).is_err());
        }
        assert!(graphql::crud_router(Router::new(), &[PRODUCT, PRODUCT], None).is_err());
    }
}
