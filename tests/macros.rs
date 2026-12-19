use arara::{
    App, Inject, Json, Path,
    axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    },
    controller, get, inject, post,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tower::ServiceExt;

struct Counter(AtomicUsize);
struct Sequence(usize);
struct Catalog(&'static str);

#[controller("/api/")]
impl Catalog {
    fn format(&self, id: usize) -> String {
        format!("{}-{id}", self.0)
    }

    #[get("/items/:id")]
    async fn item(&self, Path(id): Path<usize>) -> String {
        self.format(id)
    }

    #[arara::post("/items/{id}")]
    async fn update(
        &self,
        Path(id): Path<usize>,
        Json(value): Json<String>,
        #[inject] a: std::sync::Arc<Sequence>,
        #[arara::inject] b: Inject<Sequence>,
    ) -> String {
        assert!(Arc::ptr_eq(&a, &b.0));
        format!("{}-{value}-{}", self.format(id), a.0)
    }

    #[get("/")]
    async fn index() -> &'static str {
        "index"
    }

    #[get("/sequence")]
    #[inject]
    async fn sequence(number: Arc<Sequence>) -> String {
        number.0.to_string()
    }

    #[cfg(any())]
    #[get("/off")]
    async fn disabled() -> MissingType {
        unreachable!()
    }
}

#[controller]
impl Root {
    #[get("/*rest")]
    async fn path(Path(rest): Path<String>) -> String {
        rest
    }
}
struct Root;

async fn call(router: &arara::Router, req: Request<Body>) -> (StatusCode, String) {
    let response = router.clone().oneshot(req).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1024).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

fn update() -> Request<Body> {
    Request::post("/api/items/3")
        .header("content-type", "application/json")
        .body(Body::from(r#""arara""#))
        .unwrap()
}

#[tokio::test]
async fn controller_keeps_receiver_and_extracts_body_and_scoped_service() {
    let router = App::new()
        .service(Counter(AtomicUsize::new(1)))
        .scoped(|request| {
            let counter = request.extensions().get::<Inject<Counter>>().unwrap();
            Ok(Sequence(
                counter.0.as_ref().0.fetch_add(1, Ordering::SeqCst),
            ))
        })
        .controller(Catalog("item"))
        .into_router();
    for i in 1..=2 {
        assert_eq!(
            call(&router, update()).await,
            (StatusCode::OK, format!("item-3-arara-{i}"))
        );
    }
    for (url, expected) in [("/api", "index"), ("/api/items/3", "item-3")] {
        let req = Request::get(url).body(Body::empty()).unwrap();
        assert_eq!(call(&router, req).await, (StatusCode::OK, expected.into()));
    }
    let req = Request::get("/api/sequence").body(Body::empty()).unwrap();
    assert_eq!(call(&router, req).await, (StatusCode::OK, "5".into()));
    let req = Request::get("/api/off").body(Body::empty()).unwrap();
    assert_eq!(call(&router, req).await.0, StatusCode::NOT_FOUND);
    assert_eq!(Catalog("x").item(Path(9)).await, "x-9");
}

#[tokio::test]
async fn missing_dependency_rejects_before_handler_and_root_supports_wildcards() {
    let router = App::new().controller(Catalog("a")).into_router();
    assert_eq!(
        call(&router, update()).await,
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "serviço indisponível".into()
        )
    );
    let router = App::new().controller(Root).into_router();
    let req = Request::get("/ab/cd").body(Body::empty()).unwrap();
    assert_eq!(call(&router, req).await, (StatusCode::OK, "ab/cd".into()));
}

#[get("/")]
async fn index() -> &'static str {
    "ok"
}

#[post("/counter")]
async fn increment(#[inject] counter: Arc<Counter>) -> String {
    counter.0.fetch_add(1, Ordering::SeqCst).to_string()
}

#[inject]
async fn current(counter: Arc<Counter>) -> String {
    counter.0.load(Ordering::SeqCst).to_string()
}

#[tokio::test]
async fn standalone_macros_share_the_app_service_registry() {
    let router = App::new()
        .merge(index())
        .merge(increment())
        .get("/counter", current)
        .service(Counter(AtomicUsize::new(10)))
        .into_router();
    for (method, url, expected) in [
        ("GET", "/", "ok"),
        ("POST", "/counter", "10"),
        ("GET", "/counter", "11"),
    ] {
        let req = Request::builder()
            .method(method)
            .uri(url)
            .body(Body::empty())
            .unwrap();
        assert_eq!(call(&router, req).await, (StatusCode::OK, expected.into()));
    }
}
