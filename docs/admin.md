# Arara Admin

O Arara Admin é um painel servido pela aplicação Rust. Mostra os contadores desta instância, o catálogo de serviços, os circuitos, as tarefas Cron e o estado do barramento Redis. A interface é responsiva e usa HTML, CSS, JavaScript e SVG locais. Não exige Node.js, Grafana ou serviços de fontes.

![Visão geral com dados de uma execução do catálogo local](admin.png)

## Testar o catálogo em loopback

Na raiz do framework, use uma chave temporária para o [exemplo](../examples/admin.rs). Exiba a chave somente no seu terminal local.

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

## Operações da v0.8

Na API gerada, entre em `/admin#operacoes`. O endpoint `GET /admin/api/overview` fornece o objeto `integrations` e o sinalizador `replay`. Sistemas sem configuração aparecem como desativados. Se a consulta ao banco ou ao diário falhar, o painel indica indisponibilidade.

![Operações da API loja após o reenvio de um evento de teste](operacoes.png)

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

As métricas do painel são agregadas entre tenants desta instância. Conceda os papéis administrativos apenas a operadores da aplicação. Para agregar várias instâncias e reter séries temporais, veja o [painel provisionado no Grafana](observability.md).
