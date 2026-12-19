# TypeScript SDKs for Arara 1.0

**English** · [Português (Brasil)](pt-BR/sdk.md) · [All guides](README.md)

The CLI generates a standalone module for each API contract. Each file includes a client, type definitions, and error handling. The generated code runs in any environment that provides `fetch`, `URL`, `Headers`, and `AbortSignal`. The examples use TypeScript 5.9 and Node.js 24.

## Generate a client from your application

From the repository root, install the CLI and create a sample application. If you already have an application generated with version 1.0, skip to the export commands and run them in the application directory.

```sh
cargo install --path crates/arara-cli
arara new loja --arara-path "$PWD"
cd loja
arara generate crud produto nome:string preco:i64 ativo:bool
```

The export commands use the resources registered in the application binary. You can run them without a database, Keycloak, Redis, or Vault. The OpenAPI contract reflects the authentication, tenant, and rate limit settings in the export environment. GraphQL export requires the default `platform` feature. To serve the GraphQL endpoint at runtime, set `ARARA_GRAPHQL=1`.

```sh
cargo run -- export openapi > openapi.json
cargo run -- export graphql > schema.graphql
arara sdk openapi --input openapi.json --out sdk.ts
arara sdk graphql --input schema.graphql --out graphql.ts
tsc --strict --target ES2022 --module ES2022 sdk.ts graphql.ts
```

You can also download the contracts from the [developer portal](portal.md) if the application has it enabled. The generator reads only local files. Choose a new `.ts` file in an existing directory. To update a version-controlled SDK, generate a second copy, review the diff, and replace the previous version in source control.

## CRUD, pagination, and GraphQL

The example gets an access token from the user’s session. The client adds the Bearer prefix and accepts an asynchronous function that retrieves a fresh token for each call. Set `tenant` only for services with multi-tenancy enabled. Use the API’s base URL, including the gateway prefix if applicable. The GraphQL client appends `/graphql` automatically.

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

The generated CRUD schema provides read-only GraphQL access. It represents `ID` and `Long` as strings to preserve all 64 bits. REST represents the same values as JSON numbers. The SDK throws `RangeError` for integers outside JavaScript’s safe range. The service remains responsible for validating DTOs and checking permissions.

The REST SDK also exposes `ticketProduto()` and `eventsProduto()`. The latter returns an SSE `Response` that you can read through `response.body`. The client sends headers when opening the stream. Handle reconnection in the consumer. To cancel a request, pass an `AbortSignal` as the second argument, as in `api.listProduto({}, signal)`.

## Mutations for a custom service

For GraphQL writes, generate the SDK from the SDL of a service that defines a mutation root. Save this schema as `catalogo.graphql`.

```graphql
enum Estado { ATIVO INATIVO }
input Alteracao { id: ID! estado: Estado! }
type Query { versao: String! }
type Mutation { alterar(dados: Alteracao!): Boolean! }
```

Run `arara sdk graphql --input catalogo.graphql --out catalogo.ts`. The generator builds the field selection from the SDL. The client sends arguments in the `variables` field of the POST request.

```ts
import { createClient } from "./catalogo.js";

export function ativar(baseUrl: string, token: string, id: string) {
  const api = createClient({ baseUrl, token });
  return api.mutation.alterar({ dados: { id, estado: "ATIVO" } });
}
```

## Public API and limits

| API or format | Behavior |
| --- | --- |
| `createClient(options)` | Requires `baseUrl`. You can also supply `token`, `tenant`, and `fetch`. Use HTTPS. HTTP is allowed on localhost, 127.0.0.1, and [::1]. The client omits cookies and rejects redirects. |
| `ApiError` | Each module exports its own class. `status` holds the HTTP status code. `details` contains the JSON error body when available. A nonempty GraphQL `errors` array causes an exception even with HTTP 200 and partial data. |
| `Schemas` | OpenAPI types indexed by their original names, including `Schemas["Produto.Page"]`. Each unique `operationId` generates a method. |
| OpenAPI 3.0 in JSON | Supports GET, POST, PUT, PATCH, DELETE, scalar path and query parameters, the X-Tenant-ID header, JSON request and response bodies, SSE, and empty responses. Supports local references to `components/schemas`. YAML, schema composition, and remote references are unsupported. |
| `Types` | GraphQL types indexed by their SDL names, including input types, objects, and enums. Unrecognized custom scalars map to `unknown`. |
| GraphQL SDL | Generates one operation per `query` or `mutation` field. Full selections can have up to 8 levels and 64 fields, including the root. The SDL document allows up to 32 levels of syntactic nesting. Cyclic output types, required arguments on nested fields, interfaces, unions, extensions, and subscriptions are unsupported. |
| Files | UTF-8 input up to 2 MiB and output up to 8 MiB. Use reviewed contracts. Static types do not provide full runtime response validation. |

## Reproduce the tests

From the repository root, run the tests against the sample application you built earlier. Adjust the binary paths if you set `CARGO_TARGET_DIR`.

```sh
cargo test -p arara-cli --test sdk
cargo build -p arara-cli
python3 tests/sdk_e2e.py target/debug/arara loja/target/debug/loja
```

The script exports real contracts, compiles valid examples, and checks for expected type errors. It runs the JavaScript with a mock transport to verify headers, serialization, error handling, and cancellation. Add `--postgres` to exercise CRUD and GraphQL over HTTP against the sample store. This option requires `initdb` and `pg_ctl` on your PATH and a non-root user. The script starts and stops a temporary PostgreSQL instance on loopback with a temporary password.
