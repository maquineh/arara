# Swagger UI e OpenAPI

[English](../swagger.md) · **Português (Brasil)** · [Todos os guias](README.md)

Ao iniciar o projeto gerado com `cargo run -- serve`, abra [Swagger UI](http://127.0.0.1:3000/docs) ou baixe [openapi.json](http://127.0.0.1:3000/openapi.json). O endereço assume a porta padrão. O Arara gera OpenAPI 3.0.3 a partir dos recursos registrados no CRUD e inclui o Swagger UI no binário. O navegador acessa a mesma origem para obter JavaScript, CSS e contrato.

## Testar as rotas

1. Com Keycloak habilitado, clique em **Authorize** e cole somente o access token. A interface adiciona o prefixo `Bearer`. Ela não persiste a autorização ao recarregar a página.
2. Expanda o recurso e abra `POST`. Selecione **Try it out**, edite o JSON e execute. Use o `id` devolvido com status 201 na consulta individual, na substituição por `PUT` ou na exclusão.
3. Para ver a paginação, abra o `GET` da coleção. O padrão é `page=1&per_page=20`, com até 100 itens por página. O cabeçalho `X-Arara-Cache` informa `HIT`, `MISS` ou `BYPASS`.

Cada entrada requer todos os campos do DTO e rejeita propriedades extras, inclusive `id`. O identificador só aparece no modelo de saída. As regras de comprimento, os limites numéricos e o formato de e-mail aparecem nos schemas. As mensagens de validação de cada campo ficam em `campos` na resposta 422. Em **Try it out**, as operações alteram o banco configurado. Prefira dados de teste.

No modo protegido, cada operação informa o papel de cliente exigido por meio de `x-keycloak-role`. Para a rota `/produtos`, a leitura exige `produtos:read`, a criação e a edição exigem `produtos:write` e a exclusão exige `produtos:delete`. No modo local sem autenticação, o documento omite o esquema Bearer e esses papéis.

As URLs `/docs`, `/docs/*` e `/openapi.json` são públicas no servidor gerado. Restrinja esses caminhos no proxy ou aplique um filtro adicional se o contrato for interno. A interface não envia a especificação a validadores remotos nem permite alterar a origem por parâmetros de consulta.

## Opções do CRUD da v0.6

O contrato da aplicação gerada inclui `X-Tenant-ID` quando o isolamento está ativo e documenta os erros de cota Redis. Também descreve `POST /produtos/stream-ticket` e `GET /produtos/events`. A extensão `x-websocket` informa o caminho da conexão WebSocket. Para testar um fluxo de longa duração, use os [exemplos de cliente](realtime.md). A interface Swagger UI é mais adequada para chamadas HTTP de resposta finita.

Use `openapi::crud_document` com a feature `crud` para exportar o contrato com as mesmas opções. A função `openapi::document` continua disponível para as cinco operações HTTP básicas.

## Usar somente a documentação

A feature `swagger` funciona sem banco, Redis ou Keycloak. Para publicar o contrato de um recurso que já segue as convenções de CRUD do Arara, registre o roteador na raiz da aplicação.

```rust
use arara::{App, openapi::{self, Field, Kind, Resource}};

let produto = Resource {
    name: "Produto",
    path: "/produtos",
    fields: &[Field {
        name: "nome",
        kind: Kind::Text { min: 1, max: 120, email: false },
    }],
};
let app = App::new().merge(openapi::router("Loja", &[produto], true));
```

O último argumento descreve se os endpoints exigem autorização. Ao usar o roteador separadamente, implemente os handlers e os filtros correspondentes. Use `openapi::document("Loja", &[produto], true)` para acessar o JSON sem iniciar um servidor. `info.version` identifica a versão do Arara que gerou o documento. O CRUD inclui o roteador automaticamente.

## Distribuição

Os arquivos em [src/swagger](../../src/swagger) vêm do pacote [swagger-ui-dist 5.36.0](https://registry.npmjs.org/swagger-ui-dist/-/swagger-ui-dist-5.36.0.tgz). O pacote foi verificado com o identificador de integridade do npm `sha512-Lt6/Kb0gXmLdiabLhvso4VdJP9V7qJWB0zh0gzeXUV3+CMOTzMmvpJRSXN7EAjfwixwmoi9ezDbLHiexC7lA9A==`. O JavaScript e o CSS originais foram comprimidos com gzip. O HTML e a inicialização são específicos do Arara. A pasta inclui a [licença](../../src/swagger/LICENSE), os [avisos](../../src/swagger/NOTICE) e as [licenças das dependências do bundle](../../src/swagger/swagger-ui-bundle.js.LICENSE.txt).

Consulte a [configuração do Swagger UI](https://swagger.io/docs/open-source-tools/swagger-ui/usage/configuration/) e a [especificação OpenAPI 3.0.3](https://spec.openapis.org/oas/v3.0.3.html).
