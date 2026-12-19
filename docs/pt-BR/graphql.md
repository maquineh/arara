# GraphQL

[English](../graphql.md) · **Português (Brasil)** · [Todos os guias](README.md)

O Arara oferece dois caminhos. O comando `serve` das aplicações geradas cria um esquema de leitura a partir dos recursos CRUD. Para criar consultas e mutações com regras de negócio próprias, registre um esquema Rust com `graphql::endpoint`. Cada um ocupa `POST /graphql`. Se precisar dos dois, monte o esquema próprio em outro prefixo com `App::mount`.

## Consultar os recursos da CLI

Em um [projeto gerado](cli.md) com o recurso `produto` migrado, mantenha a feature `platform` e configure o [Keycloak](keycloak.md) da aplicação. Ative a integração no servidor.

```sh
ARARA_GRAPHQL=1 cargo run -- serve
```

A configuração fica desligada por padrão. No modo autenticado, use um access token para a audiência da API. O exemplo requer o papel de cliente `produtos:read`. Exporte o token em `TOKEN` no terminal de teste e consulte a primeira página.

```sh
curl -sS http://127.0.0.1:3000/graphql \
  -H 'Content-Type: application/json' \
  -H "Authorization: Bearer $TOKEN" \
  --data '{"query":"query Pagina($n: Int!) { produtos(perPage: $n) { items { id nome preco ativo } page perPage total totalPages } }","variables":{"n":5}}'
```

Em uma aplicação com [multi-tenancy](tenants.md), inclua também `-H 'X-Tenant-ID: acme'` e use um token com o papel `tenant:acme`. No modo de desenvolvimento em loopback sem autenticação, a consulta também fica pública. Esse modo impede multi-tenancy.

Cada coleção oferece uma página e uma consulta por ID. A rota `/produtos`, por exemplo, gera os campos `produtos` e `produtosById`. O nome dos atributos segue o cadastro do recurso. A operação aceita seleção de campos, aliases e fragmentos.

```graphql
query Comparar($a: ID!, $b: ID!) {
  primeiro: produtosById(id: $a) { ...Resumo }
  segundo: produtosById(id: $b) { ...Resumo }
}
fragment Resumo on ModelProduto {
  id
  nome
  preco
}
```

No JSON do POST, envie o texto em `query`, o nome `Comparar` em `operationName` e os IDs em `variables`, por exemplo `{"a":"1","b":"2"}`. O campo `araraVersion` está disponível mesmo em uma aplicação sem recursos registrados.

| Campo | Contrato |
| --- | --- |
| `produtos(page: Int! = 1, perPage: Int! = 20)` | Retorna uma página. `page` deve ser positivo e `perPage` admite de 1 a 100 |
| `produtosById(id: ID!)` | Retorna um produto para um ID inteiro positivo de até 64 bits |
| `id` | `ID!` serializado como texto |
| Campos de texto, booleanos e inteiros | `String!`, `Boolean!` e `Long!`, respectivamente |
| `page` e `perPage` | `Int!` no JSON da resposta |
| `total` e `totalPages` | `Long!` na resposta |

O escalar `Long` usa texto decimal para preservar valores de 64 bits em clientes JavaScript. Converta com `BigInt` quando necessário.

### Autorização, cotas e erros

O servidor autentica o POST antes de ler o corpo. Para cada consulta à coleção, o resolvedor faz um GET interno no roteador dos controllers, sem tráfego de rede. O caminho vem do registro da aplicação. Apenas os cabeçalhos de autorização e de tenant são encaminhados. Esse GET reaplica os papéis do recurso, o isolamento, a cota e o cache de leitura do REST. Dois aliases podem consumir duas unidades da cota. A seleção reduz o JSON devolvido ao cliente. A leitura no banco continua sendo a do controller.

Credenciais inválidas resultam em HTTP 401. Quando um campo falha durante a execução, a resposta HTTP 200 inclui `errors`. Os demais campos autorizados podem ter dados válidos. Para falhas do GET, examine `errors[].extensions.status`, por exemplo 403, 404 ou 429. Para esses erros a chave permanece com valor `null`. O campo `path` do erro contém o nome ou alias consultado. O corpo de erro interno é descartado. As operações de escrita do CRUD continuam nas rotas REST e preservam a [Outbox](outbox.md).

## Criar um esquema próprio com mutações

Na raiz do framework, rode o [exemplo de estoque em memória](../../examples/graphql.rs).

```sh
cargo run --locked --no-default-features --features graphql --example graphql
```

Em outro terminal, reserve quatro unidades do saldo inicial de 20 e consulte o resultado.

```sh
curl -sS http://127.0.0.1:3109/graphql -H 'Content-Type: application/json' \
  --data '{"query":"mutation Reservar($n: Int!) { reservar(quantidade: $n) }","variables":{"n":4}}'
curl -sS http://127.0.0.1:3109/graphql -H 'Content-Type: application/json' \
  --data '{"query":"{ estoque }"}'
```

O resultado de ambas as chamadas é 16. Uma reserva superior ao saldo devolve um erro sem alterar o estoque. O exemplo é local e o estado desaparece na saída.

O módulo reexporta `async_graphql`. O trecho abaixo conecta um esquema de consulta próprio a um cliente Keycloak. Para mutações, substitua `EmptyMutation` pelo seu objeto Rust e valide as permissões específicas da gravação nos resolvedores.

```rust
use arara::{App, graphql::{self, async_graphql}, keycloak::{Keycloak, Principal}};

struct Query;

#[async_graphql::Object(crate = "arara::graphql::async_graphql")]
impl Query {
    async fn eu(&self, ctx: &async_graphql::Context<'_>) -> async_graphql::Result<String> {
        Ok(ctx.data::<Principal>()?.sub.clone())
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let endpoint = graphql::endpoint(Query, async_graphql::EmptyMutation)
        .require_client_role(Keycloak::from_env()?, "perfil:read");
    App::new().merge(endpoint.router()).run("127.0.0.1:3000").await?;
    Ok(())
}
```

O endpoint próprio é público se `require_client_role` for omitido. Ele não herda automaticamente a cota, os tenants, a Outbox nem a autorização de recursos do CRUD. Defina essas regras nos filtros ou serviços da aplicação. Uma mutação não tem rollback automático em caso de cancelamento. Use transações e uma chave de idempotência quando a operação puder ser repetida.

## Limites e verificação

- Um objeto JSON por POST, com os campos `query`, `variables` e `operationName`. O corpo admite até 64 KiB. O endpoint recusa lotes, uploads e extensões. Para assinaturas em tempo real, use os [canais de eventos do Arara](realtime.md).
- Introspecção por `__schema` e `__type` desabilitada. O esquema aceita profundidade de até 8, complexidade de até 64, quatro diretivas por campo e até 256 seleções expandidas por documento. O prazo de execução do esquema é de oito segundos.
- O esquema de leitura admite oito GETs internos por operação, até 2 MiB por resposta do controller e até 2 MiB de texto projetado somando os campos do CRUD.
- Rode `cargo test --locked --no-default-features --features graphql,crud --test graphql`. O [teste integrado](../../tests/graphql_e2e.py) é chamado pelo [roteiro da API](testes-api.md) com PostgreSQL, Redis e um realm descartável.
