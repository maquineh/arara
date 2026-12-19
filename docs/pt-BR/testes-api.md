# Teste de ponta a ponta da CLI

[English](../testes-api.md) · **Português (Brasil)** · [Todos os guias](README.md)

Este roteiro usa um aplicativo gerado, um banco de teste vazio, Redis e um processo local do Keycloak. As credenciais das sete contas de serviço são aleatórias. O teste inicia o emissor em loopback, importa um realm descartável, obtém access tokens via `client_credentials` e encerra o servidor ao terminar.

## Preparar

Use Linux, Rust com Cargo, Python 3.10 ou posterior, Java 21 e uma distribuição limpa do Keycloak descompactada. O teste foi executado com Keycloak 26.4.2. Defina `KEYCLOAK_HOME` para a pasta da distribuição, com `bin/kc.sh`. O [script](../../tests/keycloak_e2e.py) copia os arquivos para um diretório temporário e ignora `data`. Evite apontar para uma instalação configurada com dados ou acesso a serviços externos.

Configure um banco PostgreSQL **descartável** com permissão de DDL e um Redis de teste. Siga os [parâmetros do banco](bancos.md) para `ARARA_POSTGRES_URL` e `ARARA_POSTGRES_CA`. Configure `ARARA_REDIS_URL`. O teste cria tabelas e deixa o esquema para inspeção. Use um banco novo para repetir. As chaves do cache usam um prefixo aleatório com expiração.

## Gerar o executável

Execute na raiz do Arara. A CLI instalada por caminho local referencia esta cópia. Os comandos mantêm o projeto gerado em um diretório temporário.

```sh
cargo install --locked --path crates/arara-cli
work=$(mktemp -d)
arara new "$work/loja" --db postgres
(
  cd "$work/loja" || exit 1
  arara generate crud produto nome:string:min=2:max=120 preco:i64:min=0 ativo:bool
  arara generate crud cliente nome:string email:email
  arara generate crud categoria nome:string:max=80
  cargo fmt --check
  cargo clippy -- -D warnings
  cargo build --locked --target-dir "$work/target"
)
ARARA_CLI_E2E=1 python3 tests/keycloak_e2e.py "$work/target/debug/loja"
```

O [teste HTTP](../../tests/cli_e2e.py) executa `plan` e `migrate`. Confere o bloqueio da inicialização com DDL pendente, a segunda migração sem mudanças, a configuração obrigatória do emissor e a recusa de acesso sem autenticação fora de loopback. Em seguida inicia três processos da API em sequência para validar os seguintes cenários.

| Cenário | Resultado esperado |
| --- | --- |
| Swagger UI e contrato OpenAPI | Arquivos locais acessíveis, DTO sem `id`, limites e papéis por método |
| Token ausente ou emitido para outra audiência | 401 e desafio Bearer |
| Leitor, cliente sem papéis ou recurso sem concessão | 403 antes de ler o corpo ou o cache quando a operação não é permitida |
| DTO com valores inválidos | 422 com erros por campo |
| CRUD autorizado | Criação com 201 e ID, consulta e edição com 200, exclusão com 204 e 404 subsequente |
| Redis ativo | MISS seguido de HIT, separação por usuário, invalidação de itens e páginas após gravações |
| Redis indisponível | Leituras pelo banco com BYPASS e mesma verificação de acesso |
| Desenvolvimento local sem autenticação | Contrato sem Bearer, validação de e-mail e cache desativado |

A variante Oracle pode ser gerada com `--db oracle`. O executável compilou no mesmo ambiente. Para validar o banco real, use Oracle Client e um esquema descartável nos termos do [roteiro Oracle](oracle-orm.md).

## Duas réplicas, dois tenants e quatro conexões de eventos

Para incluir os testes de isolamento e distribuição, use a aplicação PostgreSQL compilada acima. Comece com outro banco descartável vazio. Instale `aiohttp` 3.x em um ambiente Python isolado e crie dois schemas vazios com o usuário de testes como proprietário.

```sql
CREATE SCHEMA loja_a;
CREATE SCHEMA loja_b;
```

Substitua a chamada anterior ao script do Keycloak por esta, preservando as variáveis do banco, do Redis e da distribuição do servidor.

```sh
ARARA_CLI_E2E=1 ARARA_TENANT_E2E=1 python3 tests/keycloak_e2e.py "$work/target/debug/loja"
```

A execução inclui o contrato original, o [teste com dois processos](../../tests/tenant_e2e.py) e o [teste dos canais protegidos](../../tests/streams_e2e.py). O leitor só tem acesso ao tenant `acme`. O editor tem acesso a `acme` e `bravo`. O teste compara cache e registros com IDs idênticos, tenta trocar o tenant sem permissão e esgota uma cota usando duas réplicas. Na etapa de eventos, usa duas conexões por protocolo, uma com Bearer e outra com ticket, e verifica que nenhuma delas recebe uma alteração feita pelo mesmo usuário em outro tenant.

O [teste do Admin](../../tests/admin_e2e.py) também verifica se o modo sem autenticação impede a inicialização do painel, se os tokens de leitura e operação obedecem aos papéis de cliente e se o segredo de coleta de métricas fica separado do acesso administrativo. O agendador abre uma transação de teste e executa rollback.

O [teste distribuído](../../tests/distributed_e2e.py) usa o Redis configurado e duas réplicas da API gerada. Ele cria, atualiza e exclui produtos alternando o processo de origem. Quatro conexões SSE conferem dez entregas, sem duplicação nem cruzamento de tenants.

## Gateway, Outbox e Operações

O [teste do gateway](../../tests/gateway_e2e.py) é executado no roteiro básico. Ele sobe a API e um destino local, verifica encaminhamento, método, Bearer e papéis do Keycloak e consulta os contadores no painel.

Para acrescentar o [teste da Outbox](../../tests/platform_e2e.py), prepare outra base de teste vazia, os dois schemas do roteiro anterior e um vhost descartável de RabbitMQ. Instale `pika` no ambiente Python e `psql` no `PATH`. Aponte `ARARA_RABBITMQ_TEST_URL` para o vhost AMQP local. Configure `PGHOST`, `PGPORT`, `PGUSER`, `PGDATABASE`, autenticação e parâmetros de TLS do libpq para que `psql` acesse o mesmo banco e usuário da API. O teste usa um schema adicional com nome aleatório, altera uma constraint e simula uma falha definitiva nos dados de teste.

```sh
export ARARA_CLI_E2E=1 ARARA_TENANT_E2E=1 ARARA_OUTBOX_E2E=1
python3 tests/keycloak_e2e.py "$work/target/debug/loja"
```

O roteiro básico também executa o [teste GraphQL](../../tests/graphql_e2e.py). Com dois tenants, são verificadas consultas parciais, paginação, negação pelo papel, audiência inválida e tentativa de trocar de tenant. O teste da Outbox ativa também o Event Store e valida as tabelas planejadas. A última etapa usa o diário SQL e três servidores com o mesmo Redis. Use um usuário de banco de teste autorizado a criar schemas.

Para incluir o [teste visual](../../tests/admin_browser.py) na mesma execução, rode o bloco abaixo **antes** de iniciar o roteiro. Instale `playwright` e `grpcio` no ambiente Python e o Chromium do Playwright ou defina `CHROMIUM_BIN` para o caminho do navegador local.

```sh
(cd "$work/loja" && cargo build --locked --example saga --target-dir "$work/target")
cargo build --locked --no-default-features --features saga-sql,postgres --example saga_sql --target-dir "$work/target"
export ARARA_SAGA_SQL_EXAMPLE="$work/target/debug/examples/saga_sql"
export ARARA_CLUSTER_SCREENSHOT="$work/target/instancias.png"
export ARARA_ADMIN_BROWSER=1
export ARARA_SAGA_EXAMPLE="$work/target/debug/examples/saga"
export ARARA_ADMIN_SCREENSHOT="$work/operacoes.png"
```

O teste exige rollback quando a gravação do evento falha e verifica se a API, após reiniciar com o broker acessível, retoma o envio com o ID original. A rota de reenvio recusa o leitor, o operador sem o papel adicional e a chamada sem confirmação. O Chromium exercita o filtro de sagas, cancelamento e confirmação de reenvio, quatro larguras de tela e a saída do painel.
