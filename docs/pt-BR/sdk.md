# SDKs TypeScript do Arara 1.0

[English](../sdk.md) · **Português (Brasil)** · [Todos os guias](README.md)

A CLI gera um módulo independente por contrato. Cada arquivo contém o cliente, os tipos e o tratamento de erros. Para usar o código gerado, basta um ambiente com `fetch`, `URL`, `Headers` e `AbortSignal`. O exemplo usa TypeScript 5.9 e Node.js 24.

## Da aplicação ao cliente

Na raiz do repositório, instale a CLI e crie uma aplicação de exemplo. Se já tiver uma aplicação gerada na versão 1.0, comece pela exportação no diretório dela.

```sh
cargo install --path crates/arara-cli
arara new loja --arara-path "$PWD"
cd loja
arara generate crud produto nome:string preco:i64 ativo:bool
```

A exportação usa os recursos registrados no binário. Funciona sem banco, Keycloak, Redis ou Vault. O contrato OpenAPI reflete as opções de autenticação, tenants e cotas do ambiente de exportação. A exportação GraphQL requer a feature padrão `platform`. Para servir o endpoint em execução, defina `ARARA_GRAPHQL=1`.

```sh
cargo run -- export openapi > openapi.json
cargo run -- export graphql > schema.graphql
arara sdk openapi --input openapi.json --out sdk.ts
arara sdk graphql --input schema.graphql --out graphql.ts
tsc --strict --target ES2022 --module ES2022 sdk.ts graphql.ts
```

Os contratos também podem vir do [portal do desenvolvedor](portal.md), quando habilitado na aplicação. O gerador só lê arquivos locais. O destino deve ser um arquivo `.ts` novo e o diretório deve existir. Para atualizar um SDK já versionado, gere uma segunda cópia, revise a diferença e substitua a anterior no controle de versão.

## CRUD, paginação e GraphQL

O exemplo recebe o token da sessão do usuário. O cliente acrescenta o prefixo Bearer e aceita uma função assíncrona para buscar um token atualizado a cada chamada. Configure `tenant` somente em serviços com multi-tenancy. Use a URL base da API incluindo o prefixo do gateway, se houver. O cliente GraphQL acrescenta `/graphql` automaticamente.

```ts
import { createClient as rest, type Schemas } from "./sdk.js";
import { createClient as graphql } from "./graphql.js";

export async function testarLoja(baseUrl: string, token: () => Promise<string>) {
  const options = { baseUrl, token };
  const api = rest(options);
  const graph = graphql(options);
  const body: Schemas["Produto.Input"] = {
    nome: "Açaí", preco: 1290, ativo: true
  };
  const { id } = await api.createProduto({ body });
  try {
    const item = await api.getProduto({ id });
    const pagina = await api.listProduto({ page: 1, per_page: 10 });
    await api.updateProduto({ id, body: { ...body, preco: 1390 } });
    const atualizado = await graph.query.produtosById({ id: String(id) });
    const lista = await graph.query.produtos({ perPage: 10 });
    return { item, pagina, atualizado, lista };
  } finally {
    await api.deleteProduto({ id });
  }
}
```

O CRUD GraphQL gerado oferece leitura. `ID` e `Long` são strings para conservar os 64 bits. No REST, os mesmos valores são números JSON. O SDK lança `RangeError` se o valor inteiro estiver fora do intervalo seguro de JavaScript. A validação de DTOs e das permissões continua a cargo do serviço.

O SDK REST também expõe `ticketProduto()` e `eventsProduto()`. A segunda chamada devolve um `Response` de SSE para consumo de `response.body`. O cliente envia os cabeçalhos na própria abertura do fluxo. Trate a reconexão no consumidor. Para cancelar uma requisição, passe um `AbortSignal` como segundo argumento, por exemplo `api.listProduto({}, signal)`.

## Mutações de um serviço próprio

Para operações de escrita em GraphQL, gere o SDK a partir do SDL de um serviço que declare a raiz de mutações. Salve o trecho em `catalogo.graphql`.

```graphql
enum Estado { ATIVO INATIVO }
input Alteracao { id: ID! estado: Estado! }
type Query { versao: String! }
type Mutation { alterar(dados: Alteracao!): Boolean! }
```

Execute `arara sdk graphql --input catalogo.graphql --out catalogo.ts`. Os argumentos são enviados em `variables` no POST. O gerador monta a seleção de campos a partir do SDL.

```ts
import { createClient } from "./catalogo.js";

export function ativar(baseUrl: string, token: string, id: string) {
  const api = createClient({ baseUrl, token });
  return api.mutation.alterar({ dados: { id, estado: "ATIVO" } });
}
```

## Contrato público e limites

| Superfície | Comportamento |
| --- | --- |
| `createClient(options)` | `baseUrl` obrigatória. `token`, `tenant` e `fetch` opcionais. HTTPS ou HTTP em localhost, 127.0.0.1 e [::1]. Sem cookies ou redirecionamentos automáticos. |
| `ApiError` | Cada módulo exporta sua classe. `status` indica o código HTTP e `details` traz o erro JSON, se disponível. Um array `errors` não vazio em GraphQL gera erro mesmo com HTTP 200 e dados parciais. |
| `Schemas` | Tipos OpenAPI indexados pelo nome original, inclusive `Schemas["Produto.Page"]`. Cada `operationId` único gera um método. |
| OpenAPI 3.0 em JSON | GET, POST, PUT, PATCH, DELETE, parâmetros escalares de rota e consulta, cabeçalho X-Tenant-ID, corpos JSON, respostas JSON, SSE e respostas sem corpo. Referências locais a `components/schemas`. Sem YAML, composição de esquemas ou referências remotas. |
| `Types` | Tipos GraphQL indexados pelo nome no SDL, incluindo entradas, objetos e enums. Escalares personalizados desconhecidos são `unknown`. |
| GraphQL em SDL | Uma operação por campo de `query` ou `mutation`. Seleções completas de até 8 níveis e 64 campos, incluindo a raiz. O documento SDL aceita até 32 níveis sintáticos. Sem ciclos de saída, argumentos obrigatórios em campos aninhados, interfaces, uniões, extensões ou subscriptions. |
| Arquivos | Entrada UTF-8 de até 2 MiB e saída de até 8 MiB. Use contratos revisados. A tipagem estática não valida integralmente a resposta em execução. |

## Testes reproduzíveis

Na raiz do repositório, use a loja de exemplo compilada acima. Ajuste os caminhos dos executáveis se definir `CARGO_TARGET_DIR`.

```sh
cargo test -p arara-cli --test sdk
cargo build -p arara-cli
python3 tests/sdk_e2e.py target/debug/arara loja/target/debug/loja
```

O script exporta contratos reais, compila exemplos válidos e verifica erros de tipagem esperados. O JavaScript roda com um transporte simulado para conferir cabeçalhos, serialização, erros e cancelamento. Acrescente `--postgres` para testar o CRUD e as consultas GraphQL por HTTP na loja. Essa opção precisa de `initdb` e `pg_ctl` no PATH e de um usuário sem privilégios de root. O script cria e encerra um PostgreSQL temporário em loopback com senha efêmera.
