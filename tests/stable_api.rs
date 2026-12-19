//! Um consumidor externo compila com a API pública e exercita os contratos 1.x.
use arara::{
    App, Inject, Json, Path, Router,
    axum::{
        body::{Body, to_bytes},
        http::Request,
    },
};
use std::time::Duration;
use tower::ServiceExt;

#[tokio::test]
async fn public_consumer_v1() {
    let router: Router = App::new()
        .service(String::from("arara"))
        .get(
            "/itens/:id",
            |Path(id): Path<u32>, name: Inject<String>| async move { Json((name.to_string(), id)) },
        )
        .body_limit(8192)
        .timeout(Duration::from_secs(5))
        .into_router();
    let response = router
        .oneshot(Request::get("/itens/42").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["content-type"], "application/json");
    assert_eq!(response.headers()["x-request-id"].len(), 32);
    assert_eq!(
        to_bytes(response.into_body(), 1024).await.unwrap(),
        r#"["arara",42]"#
    );
}

#[cfg(feature = "swagger")]
mod contracts {
    use arara::openapi::{Field, Kind, Resource, crud_document};
    const PRODUCT: Resource = Resource {
        name: "Produto",
        path: "/produtos",
        fields: &[
            Field {
                name: "nome",
                kind: Kind::Text {
                    min: 1,
                    max: 120,
                    email: false,
                },
            },
            Field {
                name: "preco",
                kind: Kind::Integer {
                    min: 0,
                    max: i64::MAX,
                },
            },
            Field {
                name: "ativo",
                kind: Kind::Boolean,
            },
        ],
    };

    #[test]
    fn authenticated_multi_tenant_openapi_v1() {
        let mut baseline: serde_json::Value =
            serde_json::from_str(include_str!("contracts/openapi.json")).unwrap();
        baseline["info"]["version"] = env!("CARGO_PKG_VERSION").into();
        assert_eq!(
            crud_document("loja", &[PRODUCT], true, true, true),
            baseline
        );
    }

    #[cfg(all(feature = "graphql", feature = "crud"))]
    #[test]
    fn read_model_graphql_v1() {
        let actual = arara::graphql::crud_sdl(&[PRODUCT]).unwrap();
        assert_eq!(
            actual.trim(),
            include_str!("contracts/schema.graphql").trim()
        );
    }
}
