# Arara Admin

[English](../admin.md) · **Português (Brasil)** · [Todos os guias](README.md)

O Arara Admin é um painel servido pela aplicação Rust. Mostra as réplicas da aplicação, os contadores desta instância, o catálogo de serviços, os circuitos, as tarefas Cron e o estado do barramento Redis. A interface é responsiva e usa HTML, CSS, JavaScript e SVG locais. Não exige Node.js, Grafana ou serviços de fontes.

![Visão geral com dados de uma execução do catálogo local](../admin.png)

## Testar o catálogo em loopback

Na raiz do framework, use uma chave temporária para o [exemplo](../../examples/admin.rs). Exiba a chave somente no seu terminal local.

```sh
export ARARA_ADMIN_TOKEN="$(openssl rand -hex 32)"
printf '%s\n' "$ARARA_ADMIN_TOKEN"
cargo run --locked --no-default-features --features admin --example admin
```

Abra [o painel local](http://127.0.0.1:3107/admin) e cole o valor sem o prefixo `Bearer`. Em outro terminal, faça algumas requisições.

```sh
curl -i http://127.0.0.1:3107/api/produtos \
  -H 'Content-Type: application/json' \
  -d '{"nome":"Café","centavos":1600}'
curl http://127.0.0.1:3107/api/produtos/1
curl http://127.0.0.1:3107/api/produtos
```

O catálogo de exemplo está limitado a 1.000 registros em memória, sem autenticação nas rotas de produtos. O painel exige a chave. A cada dez segundos, a tarefa `verificar-catalogo` consulta `/health` usando descoberta e circuito. Em **Agendamentos**, pause a tarefa, observe a contagem e retome. Depois de sair, encerre o exemplo com Ctrl+C e use `unset ARARA_ADMIN_TOKEN`.

Para incluir o barramento na demonstração, exporte `ARARA_EVENT_BUS_URL` e `ARARA_EVENT_BUS_PREFIX` antes de iniciar. Cada criação de produto também publica o ID. Uma segunda tarefa anuncia o estado a cada 15 segundos. A captura acima inclui os exemplos `macros` e `realtime` em outras portas, declarados junto do catálogo em `ARARA_SERVICES`. O gráfico mostra requisições reais de teste.

## Ativar em uma API gerada

Configure o [cliente Keycloak](keycloak.md) da aplicação e a audiência do token. Use papéis de **cliente** do `ARARA_KEYCLOAK_CLIENT_ID`. Papéis de realm e permissões dos recursos CRUD não concedem acesso ao painel. Em uma API criada com `arara new` e com as migrations aplicadas, inicie o servidor com os comandos abaixo.

```sh
export ARARA_ADMIN=1
export ARARA_DB_CHECK_CRON='*/5 * * * *'
cargo run -- serve
```

Acesse [o painel da API](http://127.0.0.1:3000/admin) com um access token emitido para ela. A tarefa opcional abre e desfaz uma transação vazia a cada cinco minutos em UTC. Seu aplicativo pode registrar outras tarefas com `Application::schedule`. Os comandos `plan` e `migrate` não iniciam o agendador.

| Permissão | Operação |
| --- | --- |
| Sem token | Carregar o HTML vazio e os arquivos estáticos |
| `arara:admin:read` | Consultar `GET /admin/api/overview` |
| `arara:admin:write` | Consultar a visão geral e chamar `POST /admin/api/cron/{name}/pause` ou `POST /admin/api/cron/{name}/resume` |

O painel fica desligado por padrão. A combinação `ARARA_ADMIN=1` com `ARARA_DEV_NO_AUTH=1` impede a inicialização. A API gerada não aceita `ARARA_ADMIN_TOKEN`. A alternativa `Admin::with_token` é explícita para aplicações próprias e concede acesso de escrita. Use credenciais distintas para painel e [Prometheus](observability.md). Restrinja o acesso administrativo por rede e use HTTPS fora do desenvolvimento em loopback.

O navegador guarda o token na memória da página e o envia no cabeçalho de autorização. A saída limpa a sessão local. Um token inválido ou expirado recebe 401. A falta de permissão recebe 403. O painel consulta o servidor a cada cinco segundos enquanto a aba está visível. O botão de pausa no topo interrompe somente a atualização dos dados.

## Instâncias da aplicação

![Catálogo com quatro instâncias locais](../instancias.png)

A [visualização em celular](../instancias-mobile.png) usa os mesmos filtros.

A aba `/admin#instancias` compara as réplicas que publicam no mesmo Redis com o mesmo nome de aplicação e prefixo. Defina um prefixo diferente para cada ambiente. Ative as opções abaixo em cada réplica da API com o Keycloak já configurado. Troque `loja-01` por um nome operacional único ou omita a variável para gerar um identificador aleatório.

```sh
export ARARA_ADMIN=1
export ARARA_ADMIN_CLUSTER=1
export ARARA_REDIS_URL=redis://127.0.0.1:6379/0
export ARARA_ADMIN_CLUSTER_PREFIX=loja-homologacao
export ARARA_INSTANCE_ID=loja-01
cargo run -- serve
```

O campo `cluster` de `GET /admin/api/overview` contém os totais, o identificador local e `instances` com as amostras. Os papéis de leitura e escrita já autorizam essa consulta. A aba oferece busca por identificador e filtros por estado ou pela instância que respondeu à última consulta. Os filtros afetam apenas a tabela. As demais abas continuam identificando a réplica que atendeu a requisição no cabeçalho. A aba de instâncias é somente de consulta. Os comandos de Cron continuam locais. Em um balanceador, direcione as operações à réplica pretendida.

### Como interpretar os indicadores

- Cada processo publica uma amostra ao iniciar e renova o sinal a cada cinco segundos enquanto o painel está montado. A idade é calculada pelo relógio do Redis. A presença indica que o publicador está respondendo. Para testar a prontidão da API, consulte `/health/ready`.
- Aos 15 segundos sem sinal, a instância fica com o estado `stale` e sai dos totais. Aos 30 segundos sai da lista. Cada processo ganha um identificador interno aleatório para evitar que uma réplica sobrescreva outra com o mesmo nome. Durante uma reinicialização, podem aparecer dois processos com o mesmo rótulo até a amostra antiga expirar.
- O total de requisições soma os contadores acumulados desde a inicialização de cada réplica ativa. A latência é a média ponderada pelo número de respostas e a taxa de erros divide a soma das respostas 5xx pelo total de requisições. Reiniciar instâncias ou alterar o número de réplicas pode reduzir esses totais.
- O gráfico de tráfego soma os segundos completos disponíveis até a amostra mais antiga, alinhados pela idade das amostras. Os relógios de coleta podem divergir em frações de segundo. A distribuição compara o total acumulado entre as réplicas ativas. A partir de seis réplicas, agrupa as de menor volume em **Outras**.

Cada grupo aceita até 256 processos no período de retenção. As chaves `PREFIXO:admin:v1:{hash-da-aplicação}:members` e `PREFIXO:admin:v1:{hash-da-aplicação}:samples` usam um conjunto ordenado e um hash com expiração. A conta do Redis precisa executar `EVAL` e os comandos indicados nos [scripts de presença](../../src/admin/cluster.rs). Restrinja o acesso às chaves da aplicação e use `rediss://` fora do ambiente local. O prefixo padrão é `arara`. Um identificador explícito deve ter entre 1 e 128 caracteres ASCII entre letras, números, ponto, hífen e sublinhado. Use nomes que possam ser vistos por todos os operadores.

O Redis recebe o identificador da réplica, a versão do framework, o tempo em execução e as métricas HTTP agregadas. Tokens, parâmetros, rotas, nomes de tarefas e eventos de negócio ficam fora dessas amostras. Se o Redis falhar, `cluster.unavailable` indica a indisponibilidade na resposta e o painel preserva a visão local. O publicador tenta novamente no próximo ciclo. Para uma aplicação própria, use `Admin::cluster_from_env()?` ou `Admin::cluster(url, prefix, Some(id))?` no runtime Tokio, antes de `router()`.

### Demonstração com duas instâncias

Compile o catálogo na raiz do projeto. Com Redis local, configure a chave temporária do exemplo de loopback e as variáveis `ARARA_ADMIN_CLUSTER`, `ARARA_REDIS_URL` e `ARARA_ADMIN_CLUSTER_PREFIX` acima nos dois terminais. Use um prefixo de teste. Inicie um comando em cada terminal.

```sh
ARARA_INSTANCE_ID=catalogo-01 ARARA_ADMIN_DEMO_PORT=3107 cargo run --locked --no-default-features --features admin --example admin
ARARA_INSTANCE_ID=catalogo-02 ARARA_ADMIN_DEMO_PORT=3117 cargo run --locked --no-default-features --features admin --example admin
```

Consulte `/api/produtos` nas duas portas e abra [Instâncias](http://127.0.0.1:3107/admin#instancias). Encerre o segundo processo para acompanhar o atraso e a expiração. O catálogo tem dados locais por processo. Para repetir o [teste automatizado](../../tests/admin_cluster.rs) com um Redis descartável, execute o comando abaixo.

```sh
ARARA_REDIS_TEST_URL=redis://127.0.0.1:6379/0 cargo test --locked --no-default-features --features admin --test admin_cluster -- --include-ignored
```

## Operações da v0.8

Na API gerada, entre em `/admin#operacoes`. O endpoint `GET /admin/api/overview` fornece o objeto `integrations` e o sinalizador `replay`. Sistemas sem configuração aparecem como desativados. Se a consulta ao banco ou ao diário falhar, o painel indica indisponibilidade.

![Operações da API loja após o reenvio de um evento de teste](../operacoes.png)

- **API Gateway e gRPC** mostram rotas, serviços, chamadas e erros da instância atual. O gateway discrimina recusas de acesso.
- **Eventos persistentes** mostra os contadores locais do [cliente Kafka ou RabbitMQ](durable.md). As confirmações reiniciam com o processo. O total de publicações da Outbox vem do banco e pode ser maior.
- **Outbox transacional** agrega os schemas de todos os tenants configurados. Uma consulta que ultrapassa três segundos pode indicar indisponibilidade mesmo com o publicador ativo.
- **Sagas recentes** permite filtrar as 20 últimas atualizações por estado. Exibe nome do fluxo, etapas e horário. Os dados de entrada e resultados ficam fora do painel. Para retomar um fluxo, use o [orquestrador](saga.md) na aplicação.

### Reenviar falhas definitivas

Investigue e corrija o motivo da falha antes de usar a ação. Ela exige **os dois papéis de cliente** `arara:admin:write` e `arara:outbox:retry`. A chave da demonstração local não permite reenvios. Depois da confirmação, o navegador faz `POST /admin/api/outbox/retry` com `X-Arara-Confirm: retry-dead` e o token de acesso.

A ação recoloca na fila as falhas definitivas de **todos os tenants configurados**, preservando os IDs. Cada schema é atualizado separadamente. A nova tentativa pode produzir duplicatas. Verifique o estado no painel e use consumidores idempotentes. Para operar um único tenant, consulte [Outbox::retry_dead](outbox.md). As mensagens já isoladas na fila de falhas de um consumidor seguem um fluxo de recuperação separado.

## Interpretar os dados

- **HTTP** apresenta volume, média de requisições por segundo nos intervalos completos da janela, tempo até a resposta e proporção de erros 5xx. O ponto mais recente do gráfico representa um segundo parcial. Não são exibidos parâmetros das URLs nem dados dos usuários.
- **Serviços** lista nomes, número de origens distintas e o circuito local de cada serviço. Um circuito fechado permite chamadas. Ele não garante que o destino esteja saudável. A tela diferencia a ausência de configuração de uma falha no registro.
- **Agendamentos** mostra horários UTC e execuções. Pausar não cancela trabalho em andamento. A ação afeta somente o processo que recebeu a requisição e se perde no reinício. Em um cluster, use uma rota administrativa por réplica ou afinidade de instância. Para coordenação automática, consulte [Cron com Redis](cron.md).
- **Eventos** mostra confirmações de publicação, mensagens remotas, falhas e reconexões. O [Redis Pub/Sub](events.md) não armazena histórico para reenvio.

As métricas locais agregam os tenants desta instância. A aba Instâncias soma as métricas das réplicas ativas. Conceda os papéis administrativos apenas a operadores da aplicação. Para agregar várias instâncias e reter séries temporais, veja o [painel provisionado no Grafana](observability.md).
