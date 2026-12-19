# Dockerfile e Compose gerados

[English](../docker.md) · **Português (Brasil)** · [Todos os guias](README.md)

Cada projeto de `arara new` recebe um `Dockerfile` de duas etapas, `.dockerignore`, `compose.yaml`, um exemplo de jobs e instruções para o banco escolhido. A geração funciona sem Docker. Para construir a imagem, use Docker com BuildKit e Compose 2.17 ou posterior, com suporte a contextos adicionais.

## Subir uma aplicação PostgreSQL de desenvolvimento

Com a CLI instalada, na raiz do Arara, indique a cópia local que servirá como contexto de código. O exemplo cria o diretório da aplicação ao lado do framework.

```sh
export ARARA_CONTEXT="$PWD"
cd ..
arara new loja
cd loja
arara generate crud produto nome:string:max=120 preco:i64:min=0 ativo:bool
```

Use o bloco do `README.md` gerado para criar o `.env` com permissões restritas e credenciais hexadecimais aleatórias. Informe `ARARA_KEYCLOAK_ISSUER` com a URL HTTPS exata do realm, alcançável pelo contêiner da API. Configure a audiência e os papéis do [Keycloak](keycloak.md) para o cliente `loja`. Para a conexão do navegador aos eventos, defina `ARARA_STREAM_ORIGIN` com a origem exata da página. Saiba mais em [WebSocket e SSE](realtime.md).

```sh
docker compose --profile jobs config --quiet
docker compose --profile jobs build
docker compose run --rm api plan
```

O modo `--quiet` valida sem exibir credenciais interpoladas. Confira o plano e aplique as alterações em um banco descartável. O esquema é criado por um comando separado da inicialização da API.

```sh
docker compose run --rm api migrate
docker compose --profile jobs up -d
curl -fsS http://127.0.0.1:3000/openapi.json
docker compose --profile jobs run --rm worker publish acme 123
docker compose --profile jobs logs worker
```

| Serviço | Função e configuração |
| --- | --- |
| `api` | Binário Rust executado com UID 10001, sem capabilities e com sistema de arquivos somente leitura. A porta fica em `127.0.0.1:3000` no host. Ajuste `ARARA_PORT` se necessário |
| `postgres` | PostgreSQL 17 com volume de dados e socket Unix, sem TCP. `docker/init.sql` cria uma conta própria para a API. A conta pode criar tabelas em `public` e não é superusuária |
| `redis` | Redis com autenticação e volume. Atende ao [cache](redis.md) e ao [limite por janela](rate-limit.md), configurado para 60 requisições em 60 segundos |
| `rabbitmq` | Broker com hostname estável e volume de dados. Integra os perfis `jobs` e `events` |
| `worker` | Consumidor de `examples/jobs.rs` no perfil `jobs`. Aguarda o broker ficar saudável antes de iniciar |

Para habilitar dois tenants novos, acrescente `ARARA_TENANTS=acme:loja_a,bravo:loja_b` ao `.env`, suba o PostgreSQL e crie os schemas antes do `plan`. No exemplo, apenas o administrador cria os schemas. A conta da API passa a ser proprietária deles.

```sh
docker compose up -d --wait postgres
docker compose exec -T postgres sh -ec 'PGPASSWORD="$POSTGRES_PASSWORD" psql -v ON_ERROR_STOP=1 -U postgres -d arara' <<'SQL'
CREATE SCHEMA loja_a AUTHORIZATION arara;
CREATE SCHEMA loja_b AUTHORIZATION arara;
SQL
```

Ativar tenants em um banco com dados em `public` não transfere registros para os novos schemas. Planeje a migração dos dados e a autorização dos clientes antes de alterar o serviço.

## Eventos do CRUD com RabbitMQ

Com a imagem compilada e o `.env` preparado, exporte as opções abaixo em todas as etapas. O perfil `events` ativa o RabbitMQ sem iniciar o worker de jobs. Para um banco já em uso, planeje a interrupção das escritas enquanto atualiza o schema e as réplicas.

```sh
export ARARA_DURABLE_BACKEND=rabbitmq ARARA_OUTBOX=1
export ARARA_DURABLE_PREFIX=loja-dev ARARA_DURABLE_GROUPS=default
docker compose --profile events config --quiet
docker compose --profile events up -d --wait rabbitmq
docker compose run --rm api plan
```

Revise as tabelas e o índice indicados no plano. Aplique o SQL em um banco de desenvolvimento e inicie a API.

```sh
docker compose run --rm api migrate
docker compose --profile events up -d
curl -i http://127.0.0.1:3000/health/ready
```

Para Kafka, configure o broker externo conforme o [guia de eventos](durable.md) e dispense o perfil `events`. O Compose encaminha as variáveis de gateway e Admin, incluindo `ARARA_GATEWAY_ROUTES` e `ARARA_ADMIN`. O período de encerramento da API é de 60 segundos.

## Ativar a plataforma

O Compose encaminha `ARARA_PORTAL`, `ARARA_AUDIT` e `ARARA_AUDIT_KEY` ao serviço `api`. A auditoria exige preparação do schema com `ARARA_AUDIT=1`. Para usar [Vault](vault.md), monte os arquivos de CA e de token para leitura pelo UID 10001 em um override do Compose, configure os caminhos internos, endereço, mount e caminho KV. As credenciais do PostgreSQL local, do Redis e do RabbitMQ continuam necessárias para iniciar os próprios serviços. O bootstrap do Vault é executado pelo binário da API.

Para testar o diário de Saga compartilhado e o armazenamento de eventos no banco da API, defina `ARARA_SAGA_SQL=1` e `ARARA_EVENT_STORE=1` antes de `plan` e `migrate`. Mantenha essas opções ao iniciar a API. O Compose encaminha também `ARARA_GRAPHQL`, `ARARA_ADMIN_CLUSTER`, `ARARA_ADMIN_CLUSTER_PREFIX`, `ARARA_INSTANCE_ID`, `ARARA_FLAGS` e `ARARA_RESILIENCE`. O [guia de políticas](policies.md) traz configurações JSON de exemplo. Para ativar o [mTLS](mesh.md), monte os diretórios em modo de leitura e configure os caminhos internos do contêiner.

## Adicionar gRPC e o diário SQLite de sagas

O Compose básico publica somente HTTP. Para habilitar gRPC e Saga, salve o exemplo em `compose.override.yaml` ao lado do `compose.yaml`. Configure `TLS_DIR` como diretório com certificado e chave PEM legíveis pelo UID 10001, `SAGA_DIR` como diretório persistente gravável pelo mesmo UID e `ARARA_GRPC_TOKEN` como segredo aleatório exclusivo. Ambos os diretórios devem existir fora do código-fonte. Use um certificado que corresponda ao endereço de conexão.

```yaml
services:
  api:
    ports:
      - "127.0.0.1:50051:50051"
    environment:
      ARARA_GRPC_BIND: "0.0.0.0:50051"
      ARARA_GRPC_TOKEN: "${ARARA_GRPC_TOKEN:?configure o token gRPC}"
      ARARA_GRPC_CERT: /etc/arara/grpc/tls.crt
      ARARA_GRPC_KEY: /etc/arara/grpc/tls.key
      ARARA_SAGA_PATH: /var/lib/arara/sagas.sqlite
    volumes:
      - "${TLS_DIR:?configure TLS_DIR}:/etc/arara/grpc:ro"
      - "${SAGA_DIR:?configure SAGA_DIR}:/var/lib/arara"
```

Valide com `docker compose config --quiet` e reinicie com `docker compose up -d`. Mantenha uma réplica por diário. Veja o [guia Kubernetes e Helm](kubernetes.md) para usar um Secret de TLS e um volume persistente.

## Construção com contexto local ou Git

O Compose usa a pasta do projeto como contexto principal. O segundo contexto, `framework`, aponta para `ARARA_CONTEXT`, com padrão `../arara`. O Dockerfile copia os manifestos e o código necessário do framework e ajusta a dependência Rust dentro da etapa de build. A cópia no host permanece intacta. O projeto gerado com `--git` também usa o checkout local no build Docker. Selecione a mesma tag `v1.0.0` para manter os dois ambientes equivalentes. Credenciais do GitHub não são necessárias dentro do build.

Para construir fora do Compose, execute na pasta do aplicativo com `ARARA_CONTEXT` preenchida.

```sh
docker buildx build --load --build-context framework="$ARARA_CONTEXT" -t loja:dev .
```

Um novo tipo de arquivo de entrada, como um template HTML ou `build.rs`, pode exigir uma nova regra em `.dockerignore`. Use apenas fontes confiáveis no contexto do framework. Mantenha segredos fora do código. Para uma distribuição de produção, fixe as imagens por digest, mantenha o lockfile do projeto, separe credenciais de migração das credenciais de execução e use a gestão de segredos do ambiente.

## Variante Oracle

`arara new estoque --db oracle` gera uma configuração para [Oracle externo](bancos.md). A imagem recebe as bibliotecas de sistema. O Instant Client Basic para Linux da arquitetura da imagem deve estar descompactado em `OCI_DIR` no host. `ORA_NET_DIR` contém os arquivos de Oracle Net e a wallet se necessária. O Compose monta as duas pastas somente para leitura, em `/opt/oracle/instantclient` e `/opt/oracle/network`. Permita leitura ao UID 10001. Informe `ARARA_ORACLE_DSN` via TCPS, `ARARA_ORACLE_USER` e `ARARA_ORACLE_PASSWORD`. Confirme o plano antes de executar DDL.

## Encerrar e repetir a validação

`docker compose --profile jobs down` preserva os volumes. Conserve as credenciais para o próximo início. Uma troca dos valores no arquivo de ambiente não muda automaticamente as contas persistidas.

A suíte da CLI verifica a geração das duas variantes. Com o binário autônomo do Compose, valide também o resultado da interpolação sem iniciar serviços. Execute na raiz do Arara.

```sh
cargo test --locked -p arara-cli --test deploy
ARARA_COMPOSE_BIN=/caminho/docker-compose cargo test --locked -p arara-cli --test deploy -- --ignored
```

Referências de configuração do Docker para [contextos adicionais](https://docs.docker.com/reference/compose-file/build/#additional_contexts) e [dependências entre serviços](https://docs.docker.com/reference/compose-file/services/#depends_on).
