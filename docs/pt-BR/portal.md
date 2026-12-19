# Portal do desenvolvedor

[English](../portal.md) · **Português (Brasil)** · [Todos os guias](README.md)

Acesse `/portal` para consultar a API da aplicação em execução. A página usa os contratos publicados pelo próprio serviço. A busca, os exemplos e a navegação funcionam sem CDN ou acesso externo à internet. O servidor local continua necessário para carregar os arquivos e os contratos.

![Início rápido com o contrato da API de produtos, SDKs e exemplo de requisição](../portal.png)

[Ver o portal em uma tela de 390 pixels](../portal-mobile.png)

## Teste local sem banco

Na raiz do repositório, execute o [catálogo em memória](../../examples/portal.rs).

```sh
cargo run --no-default-features --features portal --example portal
```

Abra [o portal em loopback](http://127.0.0.1:3110/portal). A primeira consulta a `/produtos` retorna uma página vazia. Selecione `POST /produtos`, revise o corpo de exemplo e execute o cURL em outro terminal. Repita a consulta para conferir o produto criado. O catálogo aceita até mil produtos, não exige credenciais e perde os registros quando o processo termina.

Para incluir GraphQL como nas capturas, execute `cargo run --features platform --example portal`. O exemplo serve o SDL e resolve consultas usando o mesmo catálogo. Para mudar a porta, defina `ARARA_PORTAL_DEMO_PORT`.

## Aplicação gerada

Em uma [aplicação gerada pela CLI](cli.md), mantenha a feature `platform` e as configurações do banco e de autenticação. Depois das migrations, habilite o portal ao iniciar o servidor.

```sh
ARARA_PORTAL=1 cargo run -- serve
```

Com `ARARA_GRAPHQL=1` no mesmo processo, o guia GraphQL mostra o SDL, o comando de geração e a consulta de versão do esquema CRUD. As duas opções são independentes e ficam desativadas por padrão.

| Caminho | Conteúdo |
| --- | --- |
| `/portal` | Início rápido, referências e busca local com Ctrl+K ou ⌘K |
| `/portal/openapi.json` | Contrato OpenAPI para o gerador de SDKs |
| `/portal/schema.graphql` | SDL quando o portal recebe um esquema GraphQL |
| `/docs` | Swagger UI registrado pelo CRUD ou por `openapi::router` |
| `/openapi.json` | Contrato usado pelo Swagger UI |

O portal é público quando habilitado. Quem alcança os contratos pode consultar rotas, campos e nomes de papéis. Se a documentação for interna, restrinja o acesso a `/portal`, `/portal/*`, `/docs`, `/docs/*` e `/openapi.json` na entrada do serviço. Não inclua segredos nos títulos, descrições ou exemplos dos contratos.

## Da referência ao cliente

1. Busque uma operação por caminho, método, nome ou papel. Os links de cada modelo abrem a lista de campos obrigatórios, os tipos, os limites e o esquema JSON.
2. Confira **Autenticação**. Nos exemplos de rotas protegidas, `$TOKEN` representa o access token do [Keycloak](keycloak.md) e `$TENANT` identifica um [tenant autorizado](tenants.md). O portal não pede essas credenciais, não executa o código copiado e não consulta registros da API.
3. Baixe o arquivo pelo menu **Contratos**. Com a CLI instalada, gere o cliente correspondente em um arquivo novo.

```sh
arara sdk openapi --input openapi.json --out sdk.ts
arara sdk graphql --input schema.graphql --out graphql.ts
```

Os exemplos TypeScript usam o cliente compilado em `sdk.js` ou `graphql.js`. A aplicação cliente fornece `token` e `tenant` quando exigidos. Consulte o [guia dos SDKs](sdk.md) para compilar e exportar contratos sem iniciar o servidor. Antes de executar uma chamada de escrita, confira a URL, o ID e os valores ilustrativos do corpo.

## Integração com um serviço próprio

A feature `portal` inclui `swagger`. Monte os dois roteadores na raiz e use a mesma lista `resources` e a mesma configuração de autenticação do serviço. O argumento `protected` documenta as permissões. A aplicação continua responsável por aplicá-las às rotas de dados.

```rust
use arara::{App, openapi, portal};

fn documentar(app: App, resources: &[openapi::Resource], protected: bool) -> App {
    let title = "Catálogo";
    let contract = openapi::document(title, resources, protected);
    app.merge(openapi::router(title, resources, protected))
        .merge(portal::router(title, contract, None))
}
```

Passe `Some(sdl)` no lugar de `None` para publicar o esquema. No CRUD, `arara::graphql::crud_sdl(resources)?` produz o mesmo SDL do servidor de leitura com as features `graphql` e `crud`. O portal usa o formato OpenAPI 3.0 do Arara, referências locais e corpos JSON. A URL dos exemplos usa a origem atual do navegador.

## Testes

```sh
cargo test --no-default-features --features portal --test portal
cargo build --features platform --example portal
python tests/portal_browser.py
```

O teste de navegador requer Playwright para Python e Chromium. Use `CHROMIUM_BIN` para indicar um executável já instalado e `ARARA_PORTAL_SCREENSHOTS` para salvar capturas em um diretório existente. O teste inicia um catálogo temporário em loopback, verifica a cópia dos exemplos, busca, navegação, download, CRUD e consulta GraphQL quando disponível. As larguras cobertas são 320, 390, 860 e 1420 pixels.
