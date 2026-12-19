#![cfg(feature = "portal")]

use arara::{
    Router,
    axum::{
        body::{Body, to_bytes},
        http::{HeaderMap, Method, Request, StatusCode, header},
    },
    openapi, portal,
};
use serde_json::{Value, json};
use tower::ServiceExt;

async fn request(router: &Router, path: &str) -> (HeaderMap, String) {
    let response = router
        .clone()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK, "{path}");
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, 1024 * 1024).await.unwrap();
    (parts.headers, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn embeds_assets_without_interpolating_user_input() {
    let name = "Balcão </title><script>alert(1)</script>";
    let doc = openapi::document(name, &[], true);
    let router = portal::router(name, doc.clone(), None).merge(openapi::router(name, &[], true));
    let (_, meta) = request(&router, "/portal/meta.json").await;
    assert_eq!(
        serde_json::from_str::<Value>(&meta).unwrap(),
        json!({"title":name,"graphql":false})
    );
    for path in ["/portal", "/portal/"] {
        let (headers, page) = request(&router, path).await;
        let policy = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(policy.contains("default-src 'none'"));
        assert!(policy.contains("frame-ancestors 'none'"));
        assert!(!policy.contains("unsafe-inline"));
        assert!(!page.contains(name));
        assert!(page.contains("href=\"/docs\""));
        assert!(page.contains("src=\"/portal/portal.js\""));
    }
    for (file, mime) in [
        ("portal.js", "text/javascript"),
        ("portal.css", "text/css"),
        ("logo.svg", "image/svg+xml"),
        ("flight.svg", "image/svg+xml"),
    ] {
        let (headers, content) = request(&router, &format!("/portal/{file}")).await;
        assert!(
            headers[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with(mime)
        );
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert!(!content.is_empty());
    }
    for path in ["/portal/openapi.json", "/openapi.json"] {
        let (_, contents) = request(&router, path).await;
        assert_eq!(serde_json::from_str::<Value>(&contents).unwrap(), doc);
    }
    for (method, path, status) in [
        (Method::GET, "/portal/schema.graphql", StatusCode::NOT_FOUND),
        (Method::POST, "/portal", StatusCode::METHOD_NOT_ALLOWED),
    ] {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
}

#[tokio::test]
async fn serves_supplied_graphql_contract_verbatim() {
    let sdl = "type Query { versao: String! }\n";
    let app = portal::router(
        "Portal",
        openapi::document("API", &[], false),
        Some(sdl.into()),
    );
    let (_, meta) = request(&app, "/portal/meta.json").await;
    assert_eq!(
        serde_json::from_str::<Value>(&meta).unwrap()["graphql"],
        true
    );
    let (headers, body) = request(&app, "/portal/schema.graphql").await;
    assert_eq!(headers[header::CONTENT_TYPE], "text/plain; charset=utf-8");
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(body, sdl);
}
