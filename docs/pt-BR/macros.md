# Controllers e rotas com macros

[English](../macros.md) · **Português (Brasil)** · [Todos os guias](README.md)

As quatro macros vêm no pacote `arara`, inclusive com `default-features = false`. Para um controller, importe `controller` e anote o bloco `impl`. A macro lê as rotas dos métodos e os parâmetros marcados com `#[inject]`.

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

O Arara monta `GET /api/ola/:nome` e compartilha a instância do controller em um `Arc`. Métodos com `&self` podem ler a configuração do controller. Métodos estáticos dispensam o parâmetro `self`. Ambos continuam disponíveis para chamadas Rust diretas em testes.

## Criar e consultar um item

O [exemplo completo](../../examples/macros.rs) armazena até 100 itens na memória do processo. Execute `cargo run --example macros` e use outro terminal para criar um item e ler o resultado.

```sh
curl -i -H 'Content-Type: application/json' -d '{"nome":"Café"}' http://127.0.0.1:3000/api/itens
curl -i http://127.0.0.1:3000/api/itens/0
```

A primeira chamada retorna `201` e o número `0` em um catálogo vazio. A segunda devolve `200` e `{"nome":"Café"}`. Um nome vazio recebe `422` e um identificador ausente recebe `404`.

## Parâmetros e serviços

- `#[controller]` monta as rotas na raiz. `#[controller("/api")]` com `#[get("/")]` atende `/api`. Use um bloco `impl` inerente e concreto por controller, com uma anotação HTTP por método assíncrono.
- Parâmetros de caminho aceitam `:id` e `{id}`. Para capturar o restante da URL, termine a rota com `*resto` ou `{*resto}`. O prefixo e a rota começam com `/`. Defina cada captura em um segmento próprio.
- `#[inject] servico: Arc<T>` recebe a instância registrada com `service`, `shared` ou `scoped`. Também é possível declarar `#[inject] servico: Inject<T>`. Para injetar todos os argumentos `Arc<T>`, anote o método inteiro com `#[inject]`. O Arara extrai os serviços marcados antes dos demais parâmetros. Coloque `Json<T>` ou outro leitor do corpo por último entre os extratores HTTP.
- Um serviço ausente produz HTTP 500 antes da chamada do método. As fábricas por requisição podem rejeitar a chamada com outro status. Consulte os [ciclos de vida e filtros](controllers.md).
- Os nomes qualificados `#[arara::get(...)]`, `#[arara::post(...)]` e `#[arara::inject]` também funcionam no controller. Quando a dependência recebe um alias no Cargo, use esse nome nos imports.

## Rotas avulsas

Fora de um controller, `#[get]` e `#[post]` geram funções que devolvem um `Router`. Registre-as com `merge`. Em um handler passado diretamente para `App::get` ou `App::post`, use `#[inject]` na função para transformar seus argumentos `Arc<T>` em extratores de serviço. Nesse caso, mantenha todos os serviços antes do leitor do corpo.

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
