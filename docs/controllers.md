# Dependency injection, controllers, and services

**English** · [Português (Brasil)](pt-BR/controllers.md) · [All guides](README.md)

`App` injects services by type. A controller groups routes, and handlers extract dependencies with `Inject<T>`. A service is an ordinary Rust type. It requires no special derives or base classes. The API works with `default-features = false`.

## Run the example

Run `cargo run --example controllers` in a generated project or from the Arara repository root. Make two requests from a second terminal.

```sh
curl http://127.0.0.1:3000/
curl -H 'X-Nome: Raphael' http://127.0.0.1:3000/
```

The [complete example](../examples/controllers.rs) shares a messaging service and creates a `Visitante` for each request. The supplied name personalizes the greeting. Use an authenticated identity for access decisions.

| Registration | Lifetime and behavior |
| --- | --- |
| `app.service(valor)` | Shares one instance across the application. Use it for pools, queues, configuration, and services that hold no user-specific state |
| `app.shared(arc)` | Reuses an existing `Arc<T>`. Accepts `Arc<dyn Trait>` so you can swap implementations or inject a test double |
| `app.scoped(fabrica)` | Creates one instance per request. The factory receives `&Request` and can reject the request with an HTTP status |
| `app.controller(grupo)` | Registers the `Router` returned by the group’s `Controller::routes` method |

Values must implement `Send + Sync + 'static`. Filters and factories run in registration order. Register a factory after any filter whose output it needs. You can declare routes before or after services. If you register the same type twice, the last layer overrides the earlier registration. Use distinct types for configurations that must coexist. A missing required dependency returns HTTP 500 before the handler runs.

## Integrate with a generated project

The generated project calls `api::register` to set up resources. To add a custom route, edit `src/main.rs` and keep the generated `run(db)` call. The following example adds a public version endpoint.

```rust
use arara::{App, Controller, Inject, Router, axum::routing::get};

struct Versao(&'static str);
struct Sistema;

impl Controller for Sistema {
    fn routes(self) -> Router {
        Router::new().route("/versao", get(|v: Inject<Versao>| async move {
            v.0.as_ref().0
        }))
    }
}
```

Construct the application in `main` as shown in the first four lines below. Keep the final line in the asynchronous startup function, where the database is available.

```rust
let base = App::new()
    .service(Versao(env!("CARGO_PKG_VERSION")))
    .controller(Sistema);
let app = api::register(Application::new("loja").with_app(base));
app.run(db).await
```

Global filters on this base application apply to all routes, including documentation. CRUD access controls and rate limits protect the resources registered by the generator. For custom controllers, configure the [Keycloak filter](keycloak.md), [tenant selection](tenants.md), and [rate limit](rate-limit.md) for each operation.

## CRUD service

For each resource, the framework creates a controller that validates input and selects the HTTP response. After authorization, it injects a `CrudService` with the database view for the selected tenant. The service supports listing, reading, creating, replacing, and deleting records. After a successful write, the controller invalidates the cache and publishes the event. If you call the service directly, your code must handle validation, authorization, caching, and events.
