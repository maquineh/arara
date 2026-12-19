//! Portal embarcado para os contratos CRUD do Arara. Todos os arquivos são locais.

use axum::{
    Router,
    body::Bytes,
    http::header,
    routing::{MethodRouter, get},
};
use serde_json::{Value, json};

const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'";

fn asset(mime: &'static str, content: impl Into<Bytes>) -> MethodRouter {
    let bytes = content.into();
    get(move || {
        let bytes = bytes.clone();
        async move {
            (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CACHE_CONTROL, "private, no-store"),
                    (header::CONTENT_SECURITY_POLICY, POLICY),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    (header::REFERRER_POLICY, "no-referrer"),
                ],
                bytes,
            )
        }
    })
}

/// Monta `/portal` e os contratos em `/portal/openapi.json` e, quando
/// fornecido, `/portal/schema.graphql`. Use [crate::App::merge] na raiz.
/// Para o link do Swagger UI, monte também [crate::openapi::router] ou o CRUD.
///
/// O portal não exige credenciais. Em aplicações privadas, aplique uma camada
/// de autorização ao roteador inteiro, inclusive aos contratos.
pub fn router(title: &str, document: Value, graphql_sdl: Option<String>) -> Router {
    let meta = json!({"title": title, "graphql": graphql_sdl.is_some()});
    let page = asset(
        "text/html; charset=utf-8",
        include_str!("portal/index.html"),
    );
    let router = Router::new()
        .route("/portal", page.clone())
        .route("/portal/", page)
        .route(
            "/portal/meta.json",
            asset("application/json", meta.to_string()),
        )
        .route(
            "/portal/openapi.json",
            asset("application/json", document.to_string()),
        )
        .route(
            "/portal/portal.js",
            asset(
                "text/javascript; charset=utf-8",
                include_str!("portal/portal.js"),
            ),
        )
        .route(
            "/portal/portal.css",
            asset("text/css; charset=utf-8", include_str!("portal/portal.css")),
        )
        .route(
            "/portal/logo.svg",
            asset("image/svg+xml", include_str!("admin/logo.svg")),
        )
        .route(
            "/portal/flight.svg",
            asset("image/svg+xml", include_str!("portal/flight.svg")),
        );
    if let Some(sdl) = graphql_sdl {
        router.route(
            "/portal/schema.graphql",
            asset("text/plain; charset=utf-8", sdl),
        )
    } else {
        router
    }
}
