# API estável da série 1.x

[English](../estabilidade.md) · **Português (Brasil)** · [Todos os guias](README.md)

A API 1.x preserva a forma de construir o servidor, os contratos de um recurso gerado e os comandos públicos da CLI. Alterar o banco, a configuração de segurança ou a definição de um recurso pode modificar o contrato da sua aplicação. Versione os arquivos exportados junto com o código para identificar essas mudanças.

| Superfície | Compromisso de compatibilidade |
| --- | --- |
| Rust | Os tipos, métodos, traits e macros públicos documentados do framework e suas assinaturas seguem SemVer. Os nomes de importação continuam sendo `arara` e `arara::orm` |
| HTTP | Rotas CRUD, códigos de sucesso, formato dos erros, DTO, paginação, `X-Request-ID`, cabeçalho de tenant e papéis necessários permanecem compatíveis para o mesmo recurso e configuração |
| GraphQL | Nomes dos campos, tipos, nulabilidade, argumentos e serialização de `ID` e `Long` em texto são preservados |
| CLI e SDKs | Os comandos documentados, nomes e parâmetros dos métodos gerados para um contrato idêntico permanecem disponíveis. O formato do arquivo gerado e a ordem dos campos podem mudar |
| Dados | Migrations são explícitas. Revise `plan` antes de `migrate`. O servidor verifica o esquema antes de servir |

Correções entram em versões patch. Acréscimos compatíveis entram em versões minor. Uma remoção de API estável exige uma versão major e um guia de migração. Uma correção de segurança pode recusar uma entrada antes tolerada e será registrada na descrição da versão. Os crates independentes de banco e ORM seguem suas próprias versões 0.4.x. O recurso `arara.dev/v1alpha1` do [Operator](operator.md), o HTML dos painéis, o texto de diagnóstico e as integrações internas de terceiros não têm contrato de estabilidade 1.x.

## Como revisar alterações

O [teste de consumidor](../../tests/stable_api.rs) usa a biblioteca pública e compara os documentos reais com os contratos de referência da [API REST](../../tests/contracts/openapi.json) e do [GraphQL](../../tests/contracts/schema.graphql). A versão em `info.version` é normalizada. O teste de ponta a ponta compara a saída dos dois comandos `export` com os arquivos servidos pelo [portal](portal.md), mesmo com o Vault inacessível durante a exportação.

```sh
cargo test --locked --all-features --test stable_api
cargo test --locked -p arara-cli
```

Para reconstruir as referências, siga o fluxo abaixo na raiz do repositório com um diretório temporário novo. O exemplo usa dois tenants e limite habilitado. Nenhum serviço precisa estar em execução.

```sh
cargo build -p arara-cli --locked
base="$(mktemp -d)"
cli="${CARGO_TARGET_DIR:-$PWD/target}/debug/arara"
"$cli" new "$base/loja" --arara-path "$PWD"
cd "$base/loja"
"$cli" generate crud produto nome:string:max=120 preco:i64:min=0 ativo:bool
export ARARA_TENANTS=acme:loja_a,bravo:loja_b ARARA_RATE_LIMIT=60
cargo run -- export openapi > openapi.json
cargo run -- export graphql > schema.graphql
```

Revise diferenças de tipo, campos obrigatórios, novos códigos HTTP e escopos de permissão antes de aceitar alterações nas referências. Uma comparação de documentos cobre o recurso de referência. Mantenha também os testes dos clientes reais.

## Atualização da v0.9

1. Substitua a tag Git por `v1.0.0` ou atualize a cópia local. Reinstale a [CLI](cli.md).
2. Gere uma aplicação temporária com o mesmo driver. Compare `src/main.rs`, as features e os manifestos. Preserve os recursos existentes. Para ter a exportação offline, chame `app.export_from_args()?` antes de abrir pools. Para o [Vault](vault.md), execute `bootstrap_sync` antes de iniciar o runtime Tokio.
3. Ative a [auditoria](audit.md) primeiro no planejamento e na migração. Forneça a chave apenas ao servidor. Por padrão, audit, portal e GraphQL permanecem desligados.
4. Confirme a política de exposição do portal. Gere os [SDKs](sdk.md), compile os consumidores e revise os contratos antes de liberar o tráfego.
