# Injeção de dependências, controllers e serviços

[English](../controllers.md) · **Português (Brasil)** · [Todos os guias](README.md)

O `App` injeta serviços por tipo. O controller agrupa as rotas e os handlers extraem as dependências com `Inject<T>`. O serviço é um tipo Rust comum, sem derivações ou superclasses obrigatórias. A API está disponível com `default-features = false`.

## Executar o exemplo

Execute `cargo run --example controllers` no projeto gerado ou na raiz do Arara e, em um segundo terminal, faça duas requisições.

```sh
curl http://127.0.0.1:3000/
curl -H 'X-Nome: Raphael' http://127.0.0.1:3000/
```

O [exemplo completo](../../examples/controllers.rs) compartilha um serviço de mensagens e cria um `Visitante` por requisição. O nome informado serve para a saudação. A aplicação deve usar uma identidade autenticada para tomar decisões de acesso.

| Registro | Ciclo de vida |
| --- | --- |
| `app.service(valor)` | Uma instância compartilhada pelo aplicativo. Use para pools, filas, configuração e serviços sem estado do usuário |
| `app.shared(arc)` | Reutiliza um `Arc<T>` existente. Também aceita `Arc<dyn Trait>` para trocar implementações ou injetar um serviço falso |
| `app.scoped(fabrica)` | Uma instância por requisição. A fábrica recebe `&Request` e pode interromper a chamada com um status HTTP |
| `app.controller(grupo)` | Registra o `Router` que o grupo devolve em `Controller::routes` |

Os valores precisam ser `Send + Sync + 'static`. Os filtros e fábricas executam na ordem de registro. Uma fábrica que usa o resultado de um filtro precisa vir depois dele. As rotas podem ser declaradas antes ou depois dos serviços. Ao registrar duas vezes o mesmo tipo, a última camada sobrescreve o registro anterior. Use tipos distintos para configurações que precisam coexistir. A ausência de uma dependência obrigatória retorna 500 antes da execução do handler.

## Integrar com o projeto gerado

O projeto gerado chama `api::register` para montar os recursos. Para adicionar uma rota própria, adapte `src/main.rs` e mantenha o `run(db)` gerado. O exemplo abaixo acrescenta uma rota pública de versão.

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

Na função `main`, substitua a construção da aplicação pelas linhas abaixo.

```rust
let base = App::new()
    .service(Versao(env!("CARGO_PKG_VERSION")))
    .controller(Sistema);
let app = api::register(Application::new("loja").with_app(base));
app.run(db).await
```

Os filtros globais dessa base valem para todas as rotas, inclusive a documentação. O controle de acesso e as cotas do CRUD protegem os recursos registrados pelo gerador. Para controllers próprios, configure o [filtro Keycloak](keycloak.md), a [seleção de tenant](tenants.md) e o [limite de requisições](rate-limit.md) conforme a operação.

## Serviço do CRUD

Para cada recurso o framework monta um controller que valida a entrada e escolhe a resposta HTTP. Depois da autorização ele injeta `CrudService` com a visão do banco correspondente ao tenant. O serviço implementa listagem, leitura, criação, substituição e exclusão. O controller invalida o cache e publica o evento depois da persistência. Chamar o serviço diretamente exige que o código chamador cuide da validação, da autorização, do cache e dos eventos.
