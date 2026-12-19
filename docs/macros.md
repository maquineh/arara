# Controller and route macros

**English** · [Português (Brasil)](pt-BR/macros.md) · [All guides](README.md)

The `arara` package includes all four macros, even with `default-features = false`. To define a controller, import `controller` and annotate the `impl` block. The macro reads the route attributes on each method and the parameters marked with `#[inject]`.

```rust
use arara::{App, Path, controller};
use std::sync::Arc;

struct Mensagens {
    titulo: String,
}

struct BoasVindas;

#[controller("/api")]
impl BoasVindas {
    #[get("/ola/:nome")]
    async fn ola(
        &self,
        Path(nome): Path<String>,
        #[inject] mensagens: Arc<Mensagens>,
    ) -> String {
        format!("{}, {nome}!", mensagens.titulo)
    }
}

let app = App::new()
    .service(Mensagens { titulo: "Olá".into() })
    .controller(BoasVindas);
```

Arara registers `GET /api/ola/:nome` and shares the controller instance through an `Arc`. Methods that take `&self` can read the controller configuration. Static methods omit the `self` parameter. You can call either kind directly from Rust tests.

## Create and retrieve an item

The [complete example](../examples/macros.rs) stores up to 100 items in process memory. Run `cargo run --example macros` and use another terminal to create an item and retrieve it.

```sh
curl -i -H 'Content-Type: application/json' -d '{"nome":"Café"}' http://127.0.0.1:3000/api/itens
curl -i http://127.0.0.1:3000/api/itens/0
```

With an empty catalog, the first call returns `201` and the number `0`. The second returns `200` and `{"nome":"Café"}`. An empty name returns `422`. A lookup for an unknown ID returns `404`.

## Parameters and services

- `#[controller]` mounts routes at the root. Combining `#[controller("/api")]` with `#[get("/")]` serves `/api`. Use one concrete, inherent `impl` block per controller and one HTTP attribute per asynchronous route method.
- Path parameters accept both `:id` and `{id}`. To capture the rest of a URL, end the route with `*resto` or `{*resto}`. Both the prefix and route must start with `/`. Place each capture in its own segment.
- `#[inject] servico: Arc<T>` receives the instance registered with `service`, `shared`, or `scoped`. You can also declare `#[inject] servico: Inject<T>`. To inject every `Arc<T>` argument, annotate the entire method with `#[inject]`. Arara extracts marked services before other parameters. Put `Json<T>` or any other body reader last among the HTTP extractors.
- A missing service returns HTTP 500 before the method runs. Request-scoped factories can reject the call with another status. See [service lifetimes and filters](controllers.md).
- The qualified names `#[arara::get(...)]`, `#[arara::post(...)]`, and `#[arara::inject]` also work inside controllers. If you assign a dependency alias in Cargo, use that name in your imports.

## Standalone routes

Outside a controller, `#[get]` and `#[post]` generate functions that return a `Router`. Register them with `merge`. For handlers passed directly to `App::get` or `App::post`, annotate the function with `#[inject]` to turn its `Arc<T>` arguments into service extractors. In this case, list all services before the body reader.

```rust
use arara::{App, get, inject, post};
use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

#[get("/")]
async fn inicio() -> &'static str {
    "ok"
}

#[post("/visitas")]
async fn visitar(#[inject] total: Arc<AtomicUsize>) -> String {
    (total.fetch_add(1, Ordering::Relaxed) + 1).to_string()
}

#[inject]
async fn ler(total: Arc<AtomicUsize>) -> String {
    total.load(Ordering::Relaxed).to_string()
}

let app = App::new()
    .service(AtomicUsize::new(0))
    .merge(inicio())
    .merge(visitar())
    .get("/visitas", ler);
```
