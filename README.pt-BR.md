# Arara 1.0.0

[English](README.md) · **Português (Brasil)** · [Documentação](https://maquineh.github.io/arara/pt-BR/) · [Guias no GitHub](docs/pt-BR/README.md)

O Arara é um microframework Rust com rotas inspiradas no Sinatra. A CLI cria uma aplicação para PostgreSQL ou Oracle e gera uma API por recurso, com DTOs validados, documentação interativa e permissões do Keycloak. O Redis é opcional. O [Arara ORM 0.4.1](crates/arara-orm) continua independente do framework.

## Primeiros passos na v1.0

Use Rust 1.89 ou posterior. O workspace foi testado com Rust 1.98. Para ver a API de produtos em memória, execute na raiz do repositório e abra [o portal local](http://127.0.0.1:3110/portal).

```sh
cargo run --locked --no-default-features --features portal --example portal
```

![Portal do desenvolvedor com rotas, contratos e exemplos](docs/portal.png)

Para criar uma API e gerar os dois clientes sem configurar o banco, abra um novo terminal no mesmo diretório.

```sh
cargo install --locked --path crates/arara-cli
arara new loja --arara-path "$PWD"
cd loja
arara generate crud produto nome:string:max=120 preco:i64:min=0 ativo:bool
cargo run -- export openapi > openapi.json
cargo run -- export graphql > schema.graphql
arara sdk openapi --input openapi.json --out rest.ts
arara sdk graphql --input schema.graphql --out graphql.ts
```

| Recurso | Guia |
| --- | --- |
| APIs da série 1.x | [Compatibilidade, contratos de referência e atualização da v0.9](docs/pt-BR/estabilidade.md) |
| SDKs TypeScript | [Tipos e clientes de OpenAPI e GraphQL](docs/pt-BR/sdk.md) |
| Portal do desenvolvedor | [Busca, contratos e exemplos no navegador](docs/pt-BR/portal.md) |
| Auditoria | [Log HTTP e alterações de dados na transação do CRUD](docs/pt-BR/audit.md) |
| HashiCorp Vault | [KV v2, TLS, token em arquivo e autenticação Kubernetes](docs/pt-BR/vault.md) |
| Kubernetes Operator | [Instalação, CRD e reconciliação por namespace](docs/pt-BR/operator.md) |
| Desempenho | [Ensaio com autenticação, Redis, PostgreSQL e auditoria](docs/pt-BR/carga-integrada.md) |
| Homologação | [Resultados da versão](docs/pt-BR/validacao.md) e [execução pendente no Oracle 19c](docs/pt-BR/oracle19c.md) |
| Pacotes | [Preparação, simulação e publicação no crates.io](docs/pt-BR/publicacao.md) |

O código do Arara é distribuído sob [MIT](LICENSE-MIT) ou [Apache-2.0](LICENSE-APACHE), à escolha de quem usa. A distribuição no crates.io foi simulada. Até a publicação pelo mantenedor, use a cópia local ou a tag Git. O nome escolhido para distribuição é `arara-web`, importado em Rust como `arara`.

## Serviços distribuídos

| Recurso | Como usar |
| --- | --- |
| [Saga distribuída](docs/pt-BR/saga.md) | Compartilhe o diário entre réplicas usando PostgreSQL ou Oracle. Retome uma execução interrompida e proteja o progresso contra gravações tardias |
| [CQRS e Event Sourcing](docs/pt-BR/cqrs.md) | Execute comandos com controle de versão, grave fatos por tenant e fluxo, consulte projeções persistentes e reconstrua o estado por replay |
| [GraphQL](docs/pt-BR/graphql.md) | Consulte o CRUD com as permissões do REST ou registre consultas e mutações tipadas em Rust |
| [Feature flags](docs/pt-BR/policies.md) | Libere rotas para uma seleção de tenants, usuários ou percentual estável de usuários |
| [Retry, Bulkhead e Timeout](docs/pt-BR/policies.md) | Controle concorrência, tentativas e tempo por serviço no gateway e no catálogo. Reutilize a política em tarefas assíncronas |
| [Service Mesh e mTLS](docs/pt-BR/mesh.md) | Instale políticas Istio pelo Helm e configure certificados de cliente para gRPC e chamadas HTTPS de saída |
| [Admin multi-instância](docs/pt-BR/admin.md) | Veja a distribuição do tráfego, latência, erros e o último sinal de cada réplica via Redis |
| [Benchmarks e testes de carga](docs/pt-BR/performance.md) | Compare roteamento em memória e HTTP em loopback, com métricas por rodada e limites para CI |

![Arara Admin com quatro réplicas do catálogo e 944 requisições de teste](docs/instancias.png)

### Exemplos de políticas e GraphQL

Use Rust 1.89 ou posterior. Na raiz do framework, execute o exemplo de políticas e inicie o exemplo GraphQL. Os dois funcionam localmente sem serviços externos.

```sh
cargo run --locked --no-default-features --features flags --example policies
cargo run --locked --no-default-features --features graphql --example graphql
```

Em outro terminal, consulte o estoque na porta 3109.

```sh
curl -sS http://127.0.0.1:3109/graphql -H 'Content-Type: application/json' -d '{"query":"{ estoque }"}'
```

Para atualizar uma API gerada pela [CLI](docs/pt-BR/cli.md), configure o banco e siga as etapas abaixo. Use o modo SQL em todas as réplicas que coordenam os mesmos fluxos. Deixe `ARARA_SAGA_PATH` ausente nesse modo. Revise a saída do primeiro comando antes de aplicar as migrations.

```sh
export ARARA_SAGA_SQL=1 ARARA_EVENT_STORE=1
cargo run -- plan
cargo run -- migrate
ARARA_GRAPHQL=1 cargo run -- serve
```

As opções são independentes. O esquema GraphQL gerado expõe consultas. As regras dos comandos CQRS, a atualização de projeções e as etapas das sagas ficam na aplicação. A [validação da versão](docs/pt-BR/validacao.md) detalha os ambientes testados e as pendências de infraestrutura.

## Recursos da v0.8

| Recurso | O que muda na aplicação |
| --- | --- |
| [API Gateway](docs/pt-BR/gateway.md) | Encaminhe chamadas HTTP por serviço e método com autorização Keycloak, isolamento por tenant, descoberta e circuit breaker |
| [gRPC](docs/pt-BR/grpc.md) | Sirva contratos Protobuf em uma porta HTTP/2 com TLS, verificação de saúde e autenticação. Registre também seus próprios serviços |
| [Event Bus persistente](docs/pt-BR/durable.md) | Escolha Kafka ou RabbitMQ para publicação confirmada, grupos de consumo, novas tentativas e isolamento de falhas |
| [Transactional Outbox](docs/pt-BR/outbox.md) | Grave cada mudança do CRUD e seu evento na mesma transação. Use a Inbox para deduplicar efeitos no consumidor |
| [Saga](docs/pt-BR/saga.md) | Retome etapas interrompidas e compense as já concluídas em ordem inversa usando um diário SQLite persistente |
| [Kubernetes e Helm](docs/pt-BR/kubernetes.md) | Gere manifestos e chart com probes, Jobs de planejamento e migração, Secrets separados e opções de escala |
| [Arara Admin](docs/pt-BR/admin.md) | Acompanhe as integrações em **Operações**, filtre sagas e reenvie falhas definitivas da Outbox com confirmação e papéis do Keycloak |

![Operações do Arara Admin com duas rotas do gateway, chamadas gRPC, eventos publicados e três sagas de teste](docs/operacoes.png)

### Testar duas integrações sem infraestrutura externa

Execute na raiz do repositório. O primeiro exemplo testa um cliente gRPC local e encerra. O segundo sobe o gateway e um catálogo de demonstração. Em outro terminal, rode `curl -i http://127.0.0.1:3108/gateway/itens/42`.

```sh
cargo run --locked --no-default-features --features grpc --example grpc
cargo run --locked --no-default-features --features gateway --example gateway
```

Os [projetos gerados pela CLI](docs/pt-BR/cli.md) compilam a feature `platform` por padrão. Cada integração é ativada por configuração. Para usar Kafka ou RabbitMQ com o CRUD, siga o [roteiro da Outbox](docs/pt-BR/outbox.md) antes de executar `migrate`. O barramento oferece entrega **pelo menos uma vez**. Para um diário SQLite use uma única réplica por arquivo. Para várias réplicas, ative o diário SQL da v0.9. Confira os [testes e limites da versão](docs/pt-BR/validacao.md).

## Recursos da v0.7

| Recurso | Como usar |
| --- | --- |
| [Macros](docs/pt-BR/macros.md) | Marque o `impl` com `#[controller("/api")]`, as rotas com `#[get]` ou `#[post]` e os serviços com `#[inject]` |
| [Service Discovery e Circuit Breaker](docs/pt-BR/discovery.md) | Descubra instâncias estáticas ou registradas com TTL no Redis. Alterne destinos e interrompa chamadas após falhas consecutivas |
| [Prometheus, Grafana e OpenTelemetry](docs/pt-BR/observability.md) | Colete métricas HTTP com Bearer, use o dashboard com oito painéis e exporte traces OTLP/HTTP com contexto W3C |
| [Event Bus distribuído](docs/pt-BR/events.md) | Distribua eventos tipados e notificações do CRUD entre réplicas por Redis Pub/Sub, tenant e tópico |
| [Cron](docs/pt-BR/cron.md) | Agende tarefas em UTC com cinco ou seis campos e coordene a reserva de cada horário pelo Redis |
| [Arara Admin](docs/pt-BR/admin.md) | Monitore rotas, circuitos e eventos e controle tarefas com permissões do Keycloak |

### Experimentar o Arara Admin

Na raiz do repositório, rode o catálogo local e abra [o painel](http://127.0.0.1:3107/admin). Cole a chave temporária exibida no seu terminal. Esse exemplo não exige banco, Keycloak ou Redis.

```sh
export ARARA_ADMIN_TOKEN="$(openssl rand -hex 32)"
printf '%s\n' "$ARARA_ADMIN_TOKEN"
cargo run --locked --no-default-features --features admin --example admin
```

![Arara Admin com tráfego HTTP, serviços, tarefas e eventos de uma execução de teste](docs/admin.png)

Nas APIs geradas, `ARARA_ADMIN=1` ativa `/admin` com os papéis de cliente `arara:admin:read` e `arara:admin:write`. O painel, o endpoint `/metrics`, o exportador OTLP e as integrações distribuídas são configuráveis separadamente. Consulte a [validação da versão](docs/pt-BR/validacao.md) e o [guia de atualização](docs/pt-BR/cli.md).

## Recursos da v0.6

| Recurso | Como usar |
| --- | --- |
| [Injeção de dependências, controllers e serviços](docs/pt-BR/controllers.md) | `App::service`, `shared` e `scoped` registram serviços. O controller organiza rotas e os handlers recebem `Inject<T>` |
| [Multi-tenancy](docs/pt-BR/tenants.md) | Associe cada tenant a um schema. A API valida `X-Tenant-ID` contra papéis de cliente no Keycloak |
| [Limite distribuído](docs/pt-BR/rate-limit.md) | Réplicas compartilham cotas no Redis por tenant, identidade e recurso. O excesso gera 429 e `Retry-After` |
| [WebSocket e SSE](docs/pt-BR/realtime.md) | Assine as mudanças do CRUD por recurso. No navegador, use um ticket de uso único por conexão |
| [Jobs com RabbitMQ](docs/pt-BR/jobs.md) | Publique tarefas tipadas. O worker usa confirmação, tentativas limitadas e fila de falhas |
| [`arara dev`](docs/pt-BR/dev.md) | Monitora arquivos e reinicia o servidor após compilar. Se a compilação falhar, a versão anterior continua atendendo |
| [Docker e Compose](docs/pt-BR/docker.md) | `arara new` gera Dockerfile, Compose, configuração para o banco e perfil `jobs` para o broker e o worker |

Para experimentar WebSocket e SSE sem instalar os serviços externos, execute o exemplo a partir da raiz do framework.

```sh
cargo run --locked --no-default-features --features realtime --example realtime
```

Abra [a demonstração local](http://127.0.0.1:3106/). O contador recebe os mesmos eventos pelos dois protocolos. O teste de eco permite enviar texto pelo WebSocket.

![Contador em WebSocket e SSE com teste de eco](docs/realtime.png)

## Gerar uma API de produtos

Com Rust 1.89 ou posterior, instale a CLI na raiz do repositório e crie o projeto em uma pasta vizinha. Para compilar `platform` no Linux, instale compiladores C e C++, Make, pkg-config e os pacotes de desenvolvimento de OpenSSL e zlib.

```sh
cargo install --locked --path crates/arara-cli
cd ..
arara new loja --db postgres
cd loja
arara generate crud produto nome:string:min=2:max=120 preco:i64:min=0 ativo:bool
cargo check
```

Para Oracle, escolha `--db oracle` na criação. A CLI usa o caminho da cópia local do Arara. Se o projeto for compartilhado com outros desenvolvedores, use `arara new loja --git` para depender da tag `v1.0.0` do repositório público.

Exporte as [variáveis de conexão](docs/pt-BR/bancos.md) indicadas em `.env.example`. O aplicativo lê o ambiente do processo. Para PostgreSQL, informe `ARARA_POSTGRES_URL`. Em um banco de desenvolvimento exclusivo, revise o SQL antes de aplicar as mudanças.

```sh
cargo run -- plan
cargo run -- migrate
ARARA_DEV_NO_AUTH=1 arara dev
```

O modo sem autenticação só aceita loopback. Use-o sem proxy nem túnel. Abra [Swagger UI](http://127.0.0.1:3000/docs) e experimente `POST /produtos` com o JSON abaixo. O servidor devolve 201 e o identificador gerado. Use esse identificador em `GET`, `PUT` ou `DELETE /produtos/{id}`. A lista paginada fica em `GET /produtos?page=1&per_page=20`.

```json
{"nome":"Café","preco":1500,"ativo":true}
```

[Veja a tela do Swagger UI com três recursos gerados](docs/swagger.png).

## Contrato das APIs geradas

| Guia | O que a aplicação faz |
| --- | --- |
| [CLI e CRUD](docs/pt-BR/cli.md) | Registra módulos Rust editáveis, prepara o esquema com AutoMigrate e gera cinco operações por recurso |
| [Validação de DTOs](docs/pt-BR/validation.md) | Recusa campos extras, valida texto, e-mail e inteiros e retorna erros por campo em HTTP 422 |
| [Swagger UI e OpenAPI](docs/pt-BR/swagger.md) | Serve a interface local em `/docs` e a especificação em `/openapi.json` |
| [RBAC com Keycloak](docs/pt-BR/keycloak.md) | Exige o papel de cliente `produtos:read`, `produtos:write` ou `produtos:delete` conforme o método |
| [Cache Redis](docs/pt-BR/redis.md) | Separa consultas por usuário, item e página. Invalida o recurso após uma gravação |
| [Teste de ponta a ponta](docs/pt-BR/testes-api.md) | Reproduz o fluxo com a aplicação gerada, PostgreSQL, Redis e um realm descartável |

Para usar a autorização padrão, remova `ARARA_DEV_NO_AUTH`, configure `ARARA_KEYCLOAK_ISSUER` e `ARARA_KEYCLOAK_AUDIENCE` e inicie com `cargo run -- serve`. Use `ARARA_KEYCLOAK_CLIENT_ID` quando o cliente dos papéis diferir da audiência. A autorização é por operação. Filtros de posse de dados ou por órgão são responsabilidade da aplicação. A documentação é pública por padrão. Para ativar o cache, informe `ARARA_REDIS_URL` e um `ARARA_REDIS_PREFIX` exclusivo por ambiente e banco.

Aplicações existentes podem habilitar `crud` e o driver desejado ou usar `swagger`, `keycloak` e `redis` separadamente. O extrator `Validated<T>` também funciona com as features padrão desativadas. O login OIDC por sessão continua na feature `auth`. Confira a [validação da versão](docs/pt-BR/validacao.md).

## Arara ORM 0.4.1

A atualização traz `Schema::plan_migration` e `Schema::auto_migrate` para o [multi-tenancy](docs/pt-BR/tenants.md). O ORM mantém a independência do servidor HTTP.

| Recurso | Como usar |
| --- | --- |
| [Consultas entre tabelas](docs/pt-BR/joins.md) | `inner_join`, `left_join` e `filter_in_subquery` com campos de modelos e valores parametrizados |
| [Transações aninhadas](docs/pt-BR/savepoints.md) | `tx.savepoint` e `tx.transaction` permitem desfazer um trecho e continuar na transação pai |
| [Persistência em cascata](docs/pt-BR/cascata.md) | `Cascade` grava pai, filhos e vínculos em uma transação. As associações são explícitas |
| [UUID e JSON](docs/pt-BR/tipos.md) | UUID e JSONB no PostgreSQL, RAW(16) e JSON textual limitado a 4.000 bytes no perfil Oracle 19c |
| [Paginação](docs/pt-BR/schema.md) | `paginate(1, 25)` retorna registros, contagem e total de páginas |
| [Schema por locatário](docs/pt-BR/schema.md) | `db.schema("loja_a")?` qualifica o SQL dos modelos sem mudar o estado da conexão |
| [Observabilidade](docs/pt-BR/telemetria.md) | Eventos via tracing e métricas OpenTelemetry opcionais, sem texto SQL ou valores dos parâmetros |
| [CLI para bancos existentes](docs/pt-BR/gerador.md) | `arara-model` lê o catálogo e gera código Rust, com opção `--arara` para o framework |

### Instalação pelo GitHub

Use o [repositório público](https://github.com/maquineh/arara). O Cargo encontra os crates no workspace. Escolha uma das opções e mantenha as credenciais fora do manifesto. Consulte o [guia de conexão](docs/pt-BR/bancos.md) para selecionar o driver e configurar o ambiente.

```toml
[dependencies]
arara-orm = { git = "https://github.com/maquineh/arara.git", tag = "v1.0.0", default-features = false, features = ["postgres"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

Para uma aplicação web que usa `arara::orm`, a dependência do framework já inclui a biblioteca quando a feature `orm` está ativa.

```toml
[dependencies]
arara = { git = "https://github.com/maquineh/arara.git", tag = "v1.0.0", default-features = false, features = ["orm", "oracle"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

### Gerar um modelo do banco legado

A partir da raiz do projeto, com o banco configurado, execute um dos comandos abaixo. Substitua o nome de exemplo pela tabela real. Confira a saída antes de adicioná-la à aplicação. O gerador consulta os metadados e avisa quando uma coluna requer mapeamento manual.

```sh
cargo run --locked -p arara-orm --bin arara-model -- postgres public.livros --name Livro
cargo run --locked -p arara-orm --no-default-features --features oracle --bin arara-model -- oracle APP.CLIENTES --name Cliente --arara
```

### Atualização da v0.3

O ORM preserva os modelos, as migrations versionadas e os métodos anteriores. Se sua aplicação usa correspondência exaustiva sobre `Kind` ou `Value`, acrescente as variantes `Uuid` e `Json`. Ao usar os dois módulos JSON no framework, importe `arara::orm::Json` com um alias para distingui-lo do extractor HTTP `arara::Json`. A telemetria é opcional e precisa de um provedor configurado pela aplicação. Consulte os [testes de validação](docs/pt-BR/validacao.md) antes de implantar.

## Demonstração com categorias, produtos e variantes

O [catálogo de produtos](docs/pt-BR/catalogo.md) demonstra a sequência completa. Ele cria categorias, produtos e variantes, normaliza nomes antes da gravação, insere itens em lotes e consulta a árvore de relações antes e depois de restaurar um produto.

| Recurso | API e guia |
| --- | --- |
| AutoMigrate | [`plan_migration` e `auto_migrate`](docs/pt-BR/automigrate.md) para prévia do SQL e atualização aditiva do esquema |
| Exclusão lógica | [`soft_delete`, `only_deleted`, `with_deleted`, `restore` e `force_delete`](docs/pt-BR/ciclo.md) |
| Hooks | [`Hooks` para validar ou transformar dados e cancelar a operação](docs/pt-BR/ciclo.md) |
| Lotes | [`create_in_batches`, `save_in_batches`, `update_in_batches` e `delete_in_batches`](docs/pt-BR/lotes.md) |
| Preload aninhado | [`Preload` com subplanos tipados para 1:1, 1:N, N:1 e N:N](docs/pt-BR/preload.md) |

Com `ARARA_POSTGRES_URL` configurada para um banco descartável e exclusivo, rode os comandos da raiz desta distribuição. A primeira chamada apenas consulta o catálogo. A segunda cria as tabelas. A última demonstra o CRUD e reverte os dados da demonstração. As tabelas permanecem disponíveis para repetir o teste.

```sh
cargo run --locked -p arara-orm --example catalogo -- postgres plan
cargo run --locked -p arara-orm --example catalogo -- postgres up
cargo run --locked -p arara-orm --example catalogo -- postgres demo
```

O [roteiro Oracle](docs/pt-BR/catalogo.md) usa a feature `oracle` e o cliente OCI. No Oracle a validação externa ainda depende de um servidor e do cliente nativo. Confira os [resultados e comandos de validação](docs/pt-BR/validacao.md).

## Atualização da v0.2

Mantenha as migrations aplicadas e seus checksums. Modelos sem `hooks` ou `soft_delete` continuam com o comportamento anterior. Para ativar exclusão lógica em uma tabela existente, adicione uma coluna de data opcional e marque o campo no modelo. Antes de começar a excluir, atualize todos os leitores e escritores que acessam a tabela. Aplicações antigas ainda podem mostrar registros marcados ou executar DELETE físico. Após clonar o GitHub em uma pasta chamada `arara`, use `../arara/crates/arara-orm` como caminho da dependência. O [guia do ORM](docs/pt-BR/orm.md) orienta a atualização.

O [teste HTTP da versão 0.3](tests/orm_v3.rs) mostra o uso de `arara::orm` e `App::orm`, valida o rollback de um lote inválido e testa o preload de filhos e netos. A API de estoque abaixo continua como exemplo de migrations versionadas.

## Comece pela API de estoque

O exemplo usa categorias e produtos para mostrar o CRUD e o carregamento de relações em lote. Cada movimento atualiza o saldo e grava o extrato na mesma transação. O [roteiro de teste](docs/pt-BR/api-orm.md) repete uma referência e mostra como verificar o rollback.

Use Rust estável, um esquema de desenvolvimento exclusivo e as [variáveis do banco](docs/pt-BR/bancos.md). Para PostgreSQL defina `ARARA_POSTGRES_URL` antes de executar os comandos abaixo. A etapa `up` cria as tabelas do exemplo. O servidor escuta apenas em `127.0.0.1:3103` e não exige login.

```sh
export ARARA_ORM_BACKEND=postgres
cargo run --locked --no-default-features --features orm,postgres --example orm_api -- up
cargo run --locked --no-default-features --features orm,postgres --example orm_api -- serve
```

Para Oracle, use `ARARA_ORM_BACKEND=oracle` e `--features orm,oracle`. Consulte o [guia Oracle](docs/pt-BR/oracle-orm.md) para configurar o cliente nativo. A validação com servidor Oracle ainda está pendente.

Para integrar em outra aplicação, use `App::new().orm(db)` e receba `Extension<Database>` nos handlers. Crie o `Database` a partir de um clone do pool do driver já existente. A aplicação pode compartilhar o mesmo pool entre o ORM, o repositório de identidades e as operações SQL diretas. Veja [o exemplo executável](examples/orm_api.rs).

## Uso independente

Após clonar o GitHub em uma pasta chamada `arara`, use `../arara/crates/arara-orm` como caminho da dependência. O [guia do ORM](docs/pt-BR/orm.md) contém um programa completo com `#[derive(Model)]`, consultas encadeadas e transações. Neste pacote, use o caminho `../arara-v1.0.0/crates/arara-orm` como dependência se a aplicação estiver na pasta vizinha. Escolha uma só cópia dos crates em cada aplicação para manter os tipos compatíveis.

As [migrations da biblioteca](migrations) demonstram o cadastro de livros. A API de estoque possui histórico e migrations próprios. O banco de identidades usa os arquivos de [sql](sql).

## Demonstração local sem credenciais

Use Rust estável com Cargo, compilador C e linker. A primeira compilação baixa dependências e pode demorar. Na raiz do projeto execute o comando abaixo.

```sh
cargo run --locked --example login -- --demo
```

Abra [http://127.0.0.1:3000](http://127.0.0.1:3000) no mesmo computador. Use exatamente esse endereço para que os cookies e os retornos coincidam.

1. Clique em **Testar rota protegida**. Sem sessão, o resultado deve ser 401.
2. Entre com **Aurora**. Confira o **ID da conta** e teste a rota novamente. O resultado deve ser 200.
3. Clique em **Vincular Rio** e confira os dois provedores vinculados.
4. Saia e entre com **Rio**. O ID local deve continuar igual, e a resposta de `/privado` deve indicar `rio`.

![Tela da demonstração local](docs/demo.png)

A demonstração sobe dois servidores OIDC fictícios em portas locais dinâmicas. Eles usam assinatura RSA, chaves efêmeras, Discovery, JWKS, PKCE e autorização automática. O banco é SQLite em memória. Tudo se encerra com Ctrl+C. Nunca exponha o modo de demonstração à rede.

## Primeira API

Para experimentar apenas HTTP, execute `cargo run --locked --no-default-features --example hello`. Abra [a rota de exemplo](http://127.0.0.1:3000/ola/Raphael). Pare a demonstração de login antes, pois ambas usam a porta 3000.

```rust
use arara::{App, Json, Path};
use serde_json::json;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    App::new()
        .get("/ola/:nome", |Path(nome): Path<String>| async move {
            Json(json!({ "mensagem": format!("Olá, {nome}!") }))
        })
        .run("127.0.0.1:3000").await
}
```

Para consumir de outra aplicação Rust, coloque os dois projetos lado a lado. Use uma dependência local no Cargo.toml da aplicação.

```toml
[dependencies]
arara = { path = "../arara-v1.0.0", features = ["orm", "postgres"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
serde_json = "1"
```

| Perfil | Como habilitar | Conteúdo |
| --- | --- | --- |
| HTTP enxuto | `--no-default-features` | Rotas, filtros, middlewares e integração com Axum |
| Padrão | `auth` | Login OIDC, vínculos, sessões, SQLite e contrato IdentityStore |
| OpenID 2.0 | `--features openid2` | Provedor legado previamente cadastrado e verificação direta |
| PostgreSQL | `--features postgres` | Pool assíncrono, parâmetros, transações e TLS |
| Oracle | `--features oracle` | Pool OCI, trabalho bloqueante isolado e transações |
| Arara ORM | `--features orm,postgres` ou `--features orm,oracle` | Mapeamento de modelos, CRUD, relações, transações e migrations |
| ORM com métricas | `--features orm-telemetry,postgres` | Eventos e métricas do executor SQL |
| Todos | `--all-features` | Dois drivers na mesma aplicação, com repositório de identidade selecionável |

Os drivers são independentes de `auth`. Para escolher ambos sem autenticação use `--no-default-features --features postgres,oracle`. No Linux, PostgreSQL usa TLS nativo e pode exigir `libssl-dev` e `pkg-config`. Para acessar Oracle em execução, instale e configure o cliente nativo.

## Rotas e filtros

| API | Uso |
| --- | --- |
| `.get`, `.post`, `.put`, `.patch`, `.delete`, `.head`, `.options` | Aceitam `/usuarios/:id`, `/arquivos/*resto` e a sintaxe nativa do Axum |
| `.before(f)` | Recebe Request e retorna Ok(request) ou Err(response) para encerrar a cadeia |
| `.after(f)` | Recebe e devolve Response |
| `.middleware(f)` | Recebe Request e Next e pode envolver `next.run(request).await` |
| `.merge(router)`, `.mount("/api", router)` | Incorporam rotas e grupos com filtros locais |
| `.fallback(f)` | Personaliza o tratamento de rotas desconhecidas |
| `.body_limit(bytes)`, `.timeout(duration)` | Ajustam os limites de 2 MiB e 30 segundos |
| `.cors_origin("https://ui.example.org")?` | Habilita uma origem exata com credenciais. Repita para outras origens confiáveis |
| `.into_router()` | Entrega um roteador para testes, servidor próprio ou desligamento coordenado |

Os filtros globais recebem a requisição na ordem de registro e devolvem a resposta na ordem inversa. Um filtro que interrompe o fluxo pula os filtros internos. O núcleo gera um ID de requisição, registra método, modelo da rota, status e duração via `tracing`, trata pânico e inclui cabeçalhos de segurança. A compactação gzip exclui respostas privadas, com `no-store` ou com `Set-Cookie`. Configure um subscriber para ver os eventos. Confira [o exemplo mínimo](examples/hello.rs) e [os testes HTTP](tests/http.rs).

## Login e autorização

O exemplo [login.rs](examples/login.rs) lê as variáveis descritas em [.env.example](.env.example). Com configuração real, omita `--demo`. O arquivo de variáveis é um modelo, sem carregamento automático. Não comite credenciais.

O trecho abaixo monta uma rota que aceita qualquer sessão e outra que exige login diretamente pelo gov.br. O vínculo de uma conta gov.br com outra identidade mantém o provedor de entrada da sessão atual.

```rust
use arara::{App, Json, Router, auth::{Auth, AuthError, User}, axum::{Extension, routing::get}};

fn rotas(auth: Auth) -> Result<App, AuthError> {
    let perfil = Router::new().route("/perfil", get(
        |Extension(user): Extension<User>| async move { Json(user) }
    ));
    let servico = Router::new().route("/servico", get(|| async { "Acesso pelo gov.br" }));
    Ok(App::new()
        .merge(auth.routes())
        .merge(auth.protect(perfil))
        .merge(auth.require_provider("govbr", servico)?))
}
```

Use o middleware em grupos já montados e acrescente verificações de negócio para cada operação. Login pelo GitLab identifica o usuário. O acesso a projetos e grupos ainda precisa de uma decisão própria.

## Bancos de dados

Os exemplos de banco aceitam `GET /dobro/21` e devolvem `{"resultado":42}`. Configure as variáveis do banco antes de executar. Eles não dependem da tabela de identidades.

```sh
cargo run --locked --features postgres --example postgres
# http://127.0.0.1:3101/dobro/21
cargo run --locked --features oracle --example oracle
# http://127.0.0.1:3102/dobro/21
```

Para persistir os vínculos, aplique uma vez a migração do banco selecionado e defina `ARARA_STORE=postgres` ou `ARARA_STORE=oracle`. Execute `cargo run --locked --features postgres --example login` ou use a feature `oracle`. Sem essas opções, o exemplo configurado usa um arquivo SQLite local. Os vínculos sobrevivem a reinícios quando o banco e a chave HMAC são preservados. As sessões ficam na memória de cada processo.

## Guias

- [Provedores, callbacks, sessão e segurança](docs/pt-BR/login.md)
- [Perfil fechado de OpenID Authentication 2.0](docs/pt-BR/openid2.md)
- [Pools, SQL parametrizado, erros e transações](docs/pt-BR/bancos.md)
- [Migrações e contrato dos vínculos](docs/pt-BR/identidades-sql.md)
- [Resultados e comandos de validação](docs/pt-BR/validacao.md)
- [Arara ORM com ou sem servidor HTTP](docs/pt-BR/orm.md)
- [API de estoque e roteiro de verificação](docs/pt-BR/api-orm.md)
- [Relacionamentos e preloads](docs/pt-BR/relacionamentos.md)
- [Migrations e recuperação de falhas](docs/pt-BR/migrations.md)
- [Mapeamento de tipos no Oracle](docs/pt-BR/oracle-orm.md)
