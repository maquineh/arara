# Observabilidade HTTP

[English](../observability.md) · **Português (Brasil)** · [Todos os guias](README.md)

Ative a feature `observability`. Cada instância de `Observability` mantém seus próprios contadores. Clones compartilham o estado entre o servidor, o Arara Admin e a rotina de encerramento. A aplicação pode usar o coletor local de métricas sem iniciar nenhum serviço externo.

```rust
use arara::{App, observability::Observability};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let obs = Observability::from_env("pedidos")?;
    let app = obs.instrument(App::new().get("/pedidos/:id", || async { "ok" }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    let result = arara::axum::serve(listener, app.into_router())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await;
    obs.shutdown().await?;
    Ok(result?)
}
```

O nome do serviço aceita até 128 caracteres ASCII entre letras, números, ponto, hífen e sublinhado. Use `Observability::new(servico, token, endpoint)` para fornecer as opções diretamente. Passe `None` para desativar cada saída.

| Variável | Quando definida | Quando ausente |
| --- | --- | --- |
| `ARARA_METRICS_TOKEN` | Reserva `GET /metrics` com autenticação Bearer. Use de 24 a 256 letras ou números ASCII, `-` ou `_`. | A biblioteca não registra essa rota. |
| `ARARA_OTLP_ENDPOINT` | URL completa de traces OTLP/HTTP Protobuf, incluindo `/v1/traces`. Aceita HTTPS ou HTTP em loopback, sem credenciais, query ou fragmento. | A biblioteca não inicia o exportador. |
| `ARARA_GRAFANA_PASSWORD` | Senha inicial de `admin` no Compose, usada na primeira criação do volume. | Precisa ser definida para subir o Compose. |

O endpoint de métricas usa uma credencial própria e fica fora dos filtros de negócio. Não registre outra rota no mesmo caminho. A falta de credencial ou um token incorreto resulta em `401`. Mantenha essa rota em rede administrativa e use TLS ao transportar o token fora da máquina de desenvolvimento.

## Executar o exemplo

Na raiz do repositório, use Bash em um ambiente de desenvolvimento isolado com Docker Compose que aceite segredos vindos do ambiente. O exemplo abre a porta 3000 nas interfaces locais para que o Prometheus no contêiner possa acessar `host.docker.internal:3000`. Restrinja a porta à rede do Docker ou defina `ARARA_BIND` com o endereço da ponte que o contêiner alcança.

```sh
export ARARA_METRICS_TOKEN="$(openssl rand -hex 32)"
read -rsp 'Escolha a senha de admin do Grafana ' ARARA_GRAFANA_PASSWORD
echo
export ARARA_GRAFANA_PASSWORD
export ARARA_OTLP_ENDPOINT=http://127.0.0.1:4318/v1/traces
docker compose -f telemetry/compose.yaml up -d
ARARA_BIND=0.0.0.0:3000 cargo run --no-default-features --features observability --example observability
```

Em outro terminal, gere tráfego durante algumas coletas de cinco segundos.

```sh
for i in $(seq 1 30); do
  curl -s -o /dev/null "http://127.0.0.1:3000/hello/$i"
  curl -s -o /dev/null http://127.0.0.1:3000/failure
  sleep 1
done
docker compose -f telemetry/compose.yaml logs collector
```

Confira o alvo `arara` na [página do Prometheus](http://127.0.0.1:9090/targets). Entre no [painel Arara · HTTP](http://127.0.0.1:3001/d/arara-http) com `admin` e a senha escolhida no primeiro terminal. O painel exibe tráfego, proporção de erros, p95, requisições em andamento, séries por rota e saúde da coleta. As taxas precisam de pelo menos duas coletas com a mesma série. Um período sem requisições não tem p95 nem proporção de erros.

O Collector registra o recebimento de lotes no log. Para reter e consultar traces em produção, configure um exportador para seu backend em `telemetry/otel-collector.yaml`. O painel do Grafana provisionado consulta o Prometheus. Encerre a aplicação com Ctrl+C e rode `docker compose -f telemetry/compose.yaml down` no primeiro terminal. Os volumes do Grafana e Prometheus persistem.

![Oito painéis do Grafana com dados do exemplo em teste local](../grafana.png)

## Métricas e limites

| Série Prometheus | Medição |
| --- | --- |
| `arara_http_requests_total` | Respostas produzidas, incluindo 4xx e 5xx. |
| `arara_http_errors_total` | Respostas com status 5xx. |
| `arara_http_request_duration_seconds` | Histograma até produzir os cabeçalhos, inclusive nos timeouts. Um stream não mantém a medição aberta até o último byte. |
| `arara_http_in_flight` | Requisições ainda aguardando resposta. Cancelamentos liberam esse contador. |

A dimensão `service` identifica a aplicação. Contadores e histogramas usam também `method` e `route`. A biblioteca usa os padrões registrados, como `/hello/{name}`, e agrupa caminhos desconhecidos em `<fallback>`. Um método desconhecido vira `_OTHER`. Padrões acima de 256 bytes viram `<long>`. Após 255 combinações, as novas entram em `<overflow>`. O coletor ignora os padrões `/metrics`, `/admin` e `/admin/*` para excluir as consultas periódicas. URI bruta, query, corpo, credenciais e identidade do tenant ficam fora das dimensões e dos atributos de spans.

`obs.snapshot()` retorna totais locais desde a inicialização, média de latência em milissegundos, estatísticas por rota e `history`. O histórico contém até 60 contagens de respostas por segundo, em ordem cronológica. O último segundo ainda está em andamento. Os dados reiniciam com o processo. Para agregar réplicas, use Prometheus.

## Contexto distribuído

O exportador cria um span de servidor por requisição amostrada e usa `traceparent` W3C. O contexto acompanha o futuro do handler entre pontos de suspensão. Quando as features `discovery` e `observability` estão ativas, `Discovery::get` propaga o contexto automaticamente. Para um cliente próprio, use um mapa de cabeçalhos novo no handler.

```rust
let mut headers = arara::axum::http::HeaderMap::new();
arara::observability::inject_context(&mut headers);
let response = client.get(url).headers(headers).send().await?;
```

O Arara descarta `tracestate` e `baggage` de entrada. O provedor do SDK pertence à aplicação. Ele não modifica o provedor global do processo. A fila de exportação em lote tem capacidade limitada e pode descartar spans sob sobrecarga. O cliente HTTP limita cada envio a três segundos e recusa redirecionamentos. Chame `shutdown().await` uma vez após drenar as requisições. A espera pelo encerramento é limitada a cinco segundos.

## Testar

```sh
cargo test -p arara --no-default-features --features observability --lib observability
cargo test -p arara --no-default-features --features observability --test observability
```

O teste de integração inicia um receptor HTTP em loopback e verifica método de exportação, conteúdo Protobuf, identificadores do trace remoto e ausência de dados sensíveis.
