# CLI do Arara

[English](../cli.md) · **Português (Brasil)** · [Todos os guias](README.md)

Use `arara new` para criar um projeto Rust e `arara generate crud` para acrescentar uma API. A geração de arquivos não depende de acesso ao banco, ao Redis ou ao Keycloak. O pacote instalado contém somente a CLI. O projeto criado usa o framework e o ORM como dependências.

## Instalar e criar a primeira API

Com Rust 1.89 ou posterior, execute na raiz deste repositório. Inclua a pasta de binários do Cargo no `PATH`. Para compilar a plataforma no Linux, instale compiladores C e C++, Make, pkg-config e os pacotes de desenvolvimento de OpenSSL e zlib.

```sh
cargo install --locked --path crates/arara-cli
arara --version
arara new loja
cd loja
arara generate crud produto nome:string:max=120 preco:i64:min=0 ativo:bool
cargo check
```

A CLI da branch `main` gera um `README.md` em inglês e um `README.pt-BR.md` em português do Brasil para cada projeto. A tag original v1.0.0 é anterior aos modelos bilíngues.

A CLI aceita um diretório novo, sem sobrescrever um projeto existente. O banco padrão é PostgreSQL. Para Oracle, escolha `arara new estoque --db oracle`. O provider selecionado aparece em `Cargo.toml` e em `src/main.rs`.

| Como referenciar o framework | Exemplo |
| --- | --- |
| Caminho absoluto da cópia que instalou a CLI | `arara new loja` |
| Caminho de outra cópia local | `arara new loja --arara-path ../arara` |
| Git com tag `v1.0.0` | `arara new loja --git` |
| Distribuição pública após envio ao crates.io | `arara new loja --registry` |

Se a cópia de instalação já não existir, a CLI do checkout usa a dependência Git. A CLI empacotada para o crates.io usa `arara-web` por padrão. Consulte o [guia de distribuição](publicacao.md). Para compartilhar o aplicativo entre máquinas, prefira `--git` ou ajuste o caminho em `Cargo.toml`. O Git precisa de acesso ao repositório privado, inclusive em CI. Gere e versione o `Cargo.lock` do aplicativo.

A CLI também cria `Dockerfile`, `compose.yaml`, `.dockerignore` e os exemplos de [controllers](controllers.md) e [jobs](jobs.md). O guia de [Docker](docker.md) descreve o contexto adicional usado para compilar o projeto no contêiner. O perfil `jobs` inclui RabbitMQ e worker.

## Configurar o banco e testar localmente

Exporte as variáveis indicadas em `.env.example`. O programa lê o ambiente do processo. Para PostgreSQL, configure `ARARA_POSTGRES_URL`. Para Oracle, configure `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD`, `ARARA_ORACLE_DSN` e o Oracle Client. Veja [conexões, TLS e pools](bancos.md).

Em um banco descartável de desenvolvimento, rode `cargo run -- plan` e confira o SQL. Em seguida, execute os comandos abaixo. O modo sem autenticação funciona somente em loopback. Não o exponha por proxy, encaminhamento de portas ou túnel.

```sh
cargo run -- migrate
ARARA_DEV_NO_AUTH=1 cargo run -- serve
```

Em outro terminal, crie e liste os produtos.

```sh
curl -i http://127.0.0.1:3000/produtos \
  -H 'Content-Type: application/json' \
  -d '{"nome":"Café","preco":1500,"ativo":true}'
curl -i 'http://127.0.0.1:3000/produtos?page=1&per_page=20'
```

O POST devolve 201 com o `id` criado. Um preço de `-1` gera 422. Use o `id` para consultar, substituir com PUT ou excluir com DELETE. O servidor verifica se há mudanças pendentes ao iniciar. Para alterar o esquema, consulte as restrições de [AutoMigrate](automigrate.md). Use [migrations versionadas](migrations.md) para adicionar campos obrigatórios a tabelas existentes, alterar dados ou criar vínculos.

Para recompilar a cada alteração, use [`arara dev`](dev.md) no lugar de `cargo run -- serve`. Aplique DDL separadamente. Ao habilitar [multi-tenancy](tenants.md), configure a autenticação e os papéis antes de servir. A API pode compartilhar uma [cota Redis](rate-limit.md) entre réplicas. Cada recurso expõe ainda [WebSocket e SSE](realtime.md).

## Descrever novos recursos

```sh
arara generate crud cliente nome:string:min=2:max=100 email:email
arara generate crud item_pedido codigo:i64 quantidade:i64:min=1 --table itens_pedido
```

Use nomes em `snake_case` com letras ASCII minúsculas, números e sublinhados. Comece com uma letra. O limite é 30 caracteres por identificador. A tabela padrão acrescenta `s` ao recurso. Use `--table` para indicar outra tabela e rota, como `/itens_pedido`. A CLI recusa identificadores reservados e colisões com tipos gerados. O campo `id` é automático.

| Tipo | Regras |
| --- | --- |
| `string` | De 1 a 255 caracteres por padrão. Admite `min` e `max` entre 1 e 1000 |
| `email` | Endereço ASCII de 5 a 254 caracteres. Admite restrições adicionais de comprimento |
| `i64` | Inteiro assinado de 64 bits. `min` e `max` são inclusivos |
| `bool` | `true` ou `false`, sem limites numéricos |

Cada módulo em `src/api/` contém o modelo, o DTO de entrada, a [validação](validation.md) e a descrição [OpenAPI](swagger.md). Todos os campos do DTO são obrigatórios em POST e PUT. O código rejeita campos desconhecidos. Para regras personalizadas, edite o módulo e mantenha `Validate` e `RESOURCE` sincronizados. A CLI preserva módulos existentes e recusa atualizar um `src/api/mod.rs` modificado manualmente. O registro gerado conecta os recursos ao servidor e às migrations.

## Servir com autenticação

A configuração padrão exige um [access token do Keycloak](keycloak.md). Defina `ARARA_KEYCLOAK_ISSUER`, `ARARA_KEYCLOAK_AUDIENCE` e, se necessário, `ARARA_KEYCLOAK_CLIENT_ID`. Remova `ARARA_DEV_NO_AUTH`. Para ativar o [cache Redis](redis.md), defina `ARARA_REDIS_URL` e um prefixo específico para o ambiente. Execute `cargo run -- serve`.

| Operação | Sucesso | Papel de cliente |
| --- | --- | --- |
| `GET /produtos` | 200 com página de até 100 itens | `produtos:read` |
| `GET /produtos/{id}` | 200 com registro | `produtos:read` |
| `POST /produtos` | 201 com registro | `produtos:write` |
| `PUT /produtos/{id}` | 200 com registro atualizado | `produtos:write` |
| `DELETE /produtos/{id}` | 204 sem corpo | `produtos:delete` |

O endereço padrão é `127.0.0.1:3000`, configurável via `ARARA_BIND`. [Swagger UI](http://127.0.0.1:3000/docs) e [OpenAPI](http://127.0.0.1:3000/openapi.json) são públicos no aplicativo gerado. Para APIs internas, restrinja a exposição desses caminhos no proxy ou com middleware.

## Integrar com outras rotas

No projeto criado, `api::register` devolve uma `arara::crud::Application`. Para servir o CRUD em uma aplicação com rotas adicionais, use `into_app` no ramo de inicialização do servidor. O exemplo abaixo pressupõe o mesmo `db` do `main.rs` gerado e um esquema já migrado. Mantenha o tratamento de `plan` e `migrate` via `app.run(db).await` para continuar a usar os comandos de esquema.

```rust
let app = api::register(arara::crud::Application::new("loja"));
let auth = arara::keycloak::Keycloak::from_env()?;
let cache = arara::cache::RedisCache::from_env().await?;
let options = arara::crud::Options::from_env()?;
let http = app.into_app_with(db, auth, cache, options)
    .get("/health", || async { "ok" });
http.run("127.0.0.1:3000").await?;
```

Para manter os três comandos e injetar serviços no mesmo servidor, veja [Application::with_app](controllers.md). O filtro de permissões se aplica às rotas geradas. Nesse exemplo `/health` é público. Para proteger um handler próprio, veja o [filtro de papéis](keycloak.md). Consulte o [teste reproduzível da aplicação](testes-api.md) para verificar o fluxo completo.

## Atualizar para 1.0

Siga o [guia de atualização](estabilidade.md) para incorporar o carregamento de segredos antes do Tokio e a exportação offline com `cargo run -- export openapi` e `cargo run -- export graphql`. O [guia dos SDKs](sdk.md) explica os comandos `arara sdk openapi` e `arara sdk graphql`.

Atualize a dependência do projeto para `v1.0.0` ou use a cópia local correspondente. Reinstale a CLI, confira as mudanças do `Cargo.lock` e rode `cargo test`. A atualização da CLI preserva os arquivos já gerados. Para seguir as mudanças dos templates, crie um projeto separado e compare `src/main.rs`, `.env.example`, `Cargo.toml` e `compose.yaml`.

Nos projetos novos, `default = ["platform"]` e `platform = ["arara/platform"]` ficam em `[features]`. Em um projeto existente, acrescente essas entradas, preservando suas demais features e a dependência com `crud` e o driver do banco. Para uma compilação sem a plataforma, rode `cargo build --no-default-features` e desative as opções que a exigem. A CLI, o framework e o projeto gerado passam a exigir Rust 1.89. O ORM mantém o próprio manifesto. A integração automática ocorre no comando `serve`. Quem monta seu próprio servidor pode escolher `gateway`, `grpc`, `durable`, `outbox`, `saga`, `saga-sql`, `graphql`, `flags` e `cqrs` separadamente no crate `arara`.

| Ativação | Efeito |
| --- | --- |
| `ARARA_AUDIT=1` | Ativa a [auditoria](audit.md) nos três comandos. O servidor exige `ARARA_AUDIT_KEY` |
| `ARARA_VAULT_PATH` | Ativa a leitura de [segredos](vault.md) antes de abrir conexões. Configure o endereço e uma forma de autenticação |
| `ARARA_PORTAL=1` | Registra o [portal](portal.md) e os contratos públicos |
| `ARARA_SAGA_SQL=1` | Ativa o [diário distribuído](saga.md) no banco de escrita. Permite `ARARA_SAGA_SCHEMA` e exige que `ARARA_SAGA_PATH` esteja ausente |
| `ARARA_EVENT_STORE=1` | Instala `Inject<EventStores>` com acesso aos fluxos por tenant. Em modo de tenant único sem schemas, também registra `Inject<EventStore>`. Consulte [CQRS](cqrs.md) |
| `ARARA_GRAPHQL=1` | Registra `POST /graphql` com leituras dos recursos gerados. Para métodos específicos da aplicação, consulte [GraphQL](graphql.md) |
| `ARARA_FLAGS` e `ARARA_RESILIENCE` | Configuram [flags e políticas de chamada](policies.md). Em `serve` os handlers da plataforma podem solicitar `Inject<Flags>` |
| `ARARA_ADMIN_CLUSTER=1` | Ativa a aba de [instâncias](admin.md) com `ARARA_ADMIN=1` e `ARARA_REDIS_URL`. Use um prefixo por ambiente |
| `ARARA_GRPC_CLIENT_CA` e `ARARA_MTLS_*` | Configuram [mTLS](mesh.md) separadamente no servidor gRPC e nas chamadas HTTP do catálogo |
| `ARARA_GATEWAY_ROUTES` | Monta as regras sob `/gateway/`. Configure também as origens no [catálogo de serviços](gateway.md) |
| `ARARA_GRPC_BIND` | Inicia o [servidor gRPC](grpc.md) com token próprio e TLS obrigatório fora de loopback |
| `ARARA_DURABLE_BACKEND` | Instala `Inject<DurableBus>` com [Kafka ou RabbitMQ](durable.md) |
| `ARARA_OUTBOX=1` | Inclui `arara_outbox`, `arara_outbox_due` e `arara_inbox` em `plan` e `migrate`. Em `serve` exige um broker configurado e despacha os eventos do [CRUD](outbox.md) |
| `ARARA_SAGA_PATH` | Abre o diário indicado, registra `Inject<SagaStore>` e permite consultar as [sagas](saga.md) no painel |

Em uma atualização, use as mesmas opções de banco, tenants, Saga SQL, Event Store e Outbox em `plan`, `migrate` e `serve`. As tabelas de eventos são `arara_streams`, `arara_events` e `arara_views`. O diário compartilhado usa `arara_sagas_v2`. Use um ambiente de teste para conferir o SQL antes da aplicação em produção. A troca de backend das sagas não transfere arquivos SQLite automaticamente.

Reserve `/health/live` para a checagem do processo e `/health/ready` para a verificação do banco. Esta última tenta iniciar e desfazer uma transação em até dois segundos e devolve 503 em caso de falha. A saúde do broker é independente dessas respostas. Confira os arquivos em `deploy/kubernetes` e `deploy/helm/arara` no [guia de implantação](kubernetes.md).

### Integrações disponíveis desde a v0.7

A feature `crud` inclui o suporte administrativo. O método `Application::run` configura os serviços no comando `serve`. A coleta HTTP local começa automaticamente e os destinos externos dependem do ambiente. O método `into_app_with` continua disponível para aplicações que preferem montar seu próprio ciclo de vida. As macros não exigem features. Os módulos independentes são `cron`, `events`, `discovery`, `observability` e `admin`.

| Variável ou método | Comportamento |
| --- | --- |
| `ARARA_ADMIN=1` | Ativa o [painel](admin.md) com Keycloak. Reserve o prefixo `/admin` |
| `ARARA_METRICS_TOKEN` e `ARARA_OTLP_ENDPOINT` | Ativam as [saídas](observability.md) de métricas em `/metrics` e traces separadamente |
| `ARARA_SERVICES` ou `ARARA_DISCOVERY_URL` | Registra `Inject<Discovery>`. Para anunciar esta API, defina também `ARARA_SERVICE_NAME` e `ARARA_SERVICE_URL` com o registro Redis |
| `ARARA_EVENT_BUS_URL` | Registra `Inject<EventBus>` e publica as alterações do CRUD após a gravação. Use um prefixo por aplicação e ambiente |
| `Application::schedule` | Registra tarefas em `serve`. O template usa `ARARA_DB_CHECK_CRON` para uma verificação opcional do banco |
| `ARARA_CRON_REDIS_URL` e `ARARA_CRON_PREFIX` | Coordenam uma reserva por ocorrência da tarefa entre instâncias |

Em `serve`, os handlers também podem receber `Inject<Scheduler>` e `Inject<Observability>`. O encerramento por SIGINT ou SIGTERM dá até três segundos para drenar conexões, remove o anúncio do serviço, encerra as tarefas e a ponte de eventos e solicita a exportação dos spans pendentes. Clientes de streams devem se reconectar.

Projetos novos incluem os exemplos `macros`, `discovery`, `events`, `cron` e `admin`. Execute-os com `cargo run --example NOME`. Veja as configurações nos guias de cada recurso.
