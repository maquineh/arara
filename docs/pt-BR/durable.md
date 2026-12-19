# Event Bus persistente com Kafka ou RabbitMQ

[English](../durable.md) · **Português (Brasil)** · [Todos os guias](README.md)

A feature `durable` oferece `arara::durable::DurableBus`. Cada barramento usa um broker. A entrega pode se repetir. Grave o efeito de negócio e a chave de deduplicação na mesma transação. O [Transactional Outbox](outbox.md) fornece `Outbox::consume_once` para esse caso. Para mensagens transitórias destinadas a WebSocket e SSE, a [ponte Redis](events.md) continua disponível.

## Executar em desenvolvimento

Use um broker descartável. Para compilar a feature em Linux, instale um compilador C e C++, Make, pkg-config e os pacotes de desenvolvimento de OpenSSL e zlib. O `rdkafka-sys` compila a librdkafka a partir do código-fonte. A CLI da v0.9 habilita a feature `platform` por padrão e já inclui o [exemplo](../../examples/durable.rs).

**RabbitMQ** precisa de um vhost em que a credencial possa declarar filas duráveis, publicar e consumir. Informe a URL por variável de ambiente. No exemplo local a conta guest é restrita ao loopback.

```sh
export ARARA_DURABLE_BACKEND=rabbitmq
export ARARA_RABBITMQ_URL='amqp://guest:guest@127.0.0.1:5672/%2f'
```

**Kafka** precisa de um cluster acessível nos endereços anunciados pelos brokers. Para o teste local, permita a criação automática de tópicos. Em produção, prefira provisionar os tópicos e as permissões antecipadamente.

```sh
export ARARA_DURABLE_BACKEND=kafka
export ARARA_KAFKA_BROKERS=127.0.0.1:9092
export ARARA_KAFKA_TLS=0
```

Com um dos dois conjuntos de variáveis, execute a partir da raiz do framework. O produtor encerra antes da leitura. Cada consumidor lê uma cópia, confirma o processamento e encerra. Os dois retornam o mesmo ID, sem exibir o corpo do evento.

```sh
export ARARA_DURABLE_PREFIX=loja-dev
export ARARA_DURABLE_GROUPS=faturamento,auditoria
cargo run --locked --no-default-features --features durable --example durable -- enviar acme pedidos
cargo run --locked --no-default-features --features durable --example durable -- receber acme pedidos faturamento
cargo run --locked --no-default-features --features durable --example durable -- receber acme pedidos auditoria
```

Em uma aplicação gerada por `arara new`, use `cargo run --example durable -- enviar acme pedidos` e a mesma forma para `receber`. Ao consumir uma notificação do CRUD, informe o mesmo prefixo da API, o tenant autorizado e o nome da coleção, por exemplo `produtos`. O tenant de uma aplicação sem multi-tenancy é `default`.

## Configuração

| Variável | Comportamento |
| --- | --- |
| `ARARA_DURABLE_BACKEND` | `kafka` ou `rabbitmq`. A ausência mantém o barramento desativado |
| `ARARA_DURABLE_PREFIX` | Prefixo único por aplicação e ambiente. Padrão `arara` em `DurableBus::from_env()`. O comando `serve` usa `from_env_for` com o nome do projeto |
| `ARARA_DURABLE_GROUPS` | De 1 a 32 grupos distintos, separados por vírgula. Padrão `default`. Configure os mesmos grupos nos produtores e nas réplicas de consumo |
| `ARARA_RABBITMQ_URL` | URL `amqp://` ou `amqps://` com vhost. Use AMQPS fora do teste local |
| `ARARA_KAFKA_BROKERS` | Lista `host:porta,host:porta`. IPv6 usa colchetes. Sem credenciais na lista |
| `ARARA_KAFKA_TLS` | `1` por padrão. Reserve `0` para testes isolados sem autenticação |
| `ARARA_KAFKA_USERNAME` e `ARARA_KAFKA_PASSWORD` | O par ativa SASL/SCRAM-SHA-512. Requer TLS e ambos os valores |
| `ARARA_OUTBOX` | `1` habilita a gravação transacional dos eventos do CRUD. Requer migrations e broker configurado no comando `serve` |

O construtor valida a configuração sem aguardar a disponibilidade do broker. Assim a API pode aceitar transações e manter os eventos pendentes no banco durante uma queda. Ativar só o barramento registra `Inject<DurableBus>` e os contadores no Admin. Para publicação automática do CRUD, ative também a outbox. Use segredos distintos por ambiente e limite as credenciais aos recursos necessários.

## Publicar e consumir

```rust
use arara::durable::{DurableBus, Event, HandlerError};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Pedido { numero: u64 }

async fn exemplo(bus: &DurableBus) -> Result<(), arara::durable::Error> {
    let pedido = Event::typed("acme", "pedidos", Pedido { numero: 42 })?;
    bus.publish(&pedido).await?;
    bus.consume(
        "acme", "pedidos", "faturamento",
        |event| async move {
            let pedido: Pedido = event.payload().map_err(|_| HandlerError::Reject)?;
            if pedido.numero == 0 {
                return Err(HandlerError::Reject);
            }
            // Substitua pela operação idempotente no banco antes de retornar Ok.
            Ok(())
        },
        async { let _ = tokio::signal::ctrl_c().await; },
    ).await
}
```

`Event::new` aceita `serde_json::Value`. `Event::typed` serializa um tipo Rust. O envelope JSON contém `id`, `tenant`, `topic` e `data` e tem limite de 256 KiB. ID, tenant, tópico e grupo aceitam de 1 a 128 caracteres ASCII entre letras, números, ponto, hífen e sublinhado. O prefixo aceita até 64 caracteres, começando por letra ou número. O namespace `amq.` e o prefixo `amq` são reservados.

A aplicação autoriza o tenant antes de publicar e escolhe os escopos dos consumidores a partir de configuração confiável. O consumidor verifica o tenant e o tópico do envelope antes de chamar o handler. O nome físico separa rotas. A proteção de acesso depende das ACLs do broker.

| Retorno do handler | Efeito |
| --- | --- |
| `Ok(())` | Confirma a mensagem no RabbitMQ ou o próximo offset da partição Kafka |
| `Err(HandlerError::Retry)` | Encerra o consumo com `Error::Retry` sem ACK nem commit. Reinicie o consumidor com espera progressiva para reentregar |
| `Err(HandlerError::Reject)` | Aguarda confirmação da cópia na quarentena do grupo antes de confirmar o original |

Eventos inválidos também vão à quarentena. A falha ao copiar mantém o original sem confirmação. A chamada `consume` processa um evento por vez e termina a entrega atual quando o sinal de parada chega. Defina prazos para o handler menores que o intervalo máximo de polling do Kafka. Supervisione o processo ou reinicie o consumo em caso de erro. Ao encerrar o serviço, sinalize a parada, aguarde as tarefas e chame `bus.shutdown().await`.

## Persistência, retenção e destinos físicos

- **RabbitMQ** declara uma fila durável por tenant, tópico e grupo e publica com `delivery_mode=2` e `mandatory=true`. Exige um ACK sem devolução para cada grupo. As filas de grupos configurados recebem mensagens mesmo sem consumidores ativos. Incluir um grupo novo vale para as publicações seguintes. Remover o grupo não exclui nem esvazia a fila existente. Uma falha depois da confirmação de parte das filas pode gerar duplicatas ao reenviar.
- **Kafka** publica uma vez por evento com `acks=all`, idempotência do produtor e chave igual ao ID do evento. Cada grupo consome o mesmo tópico com commits explícitos. Grupos novos começam no offset mais antigo disponível. Eventos fora da retenção podem se perder. Ajuste particionamento, replicação, retenção e mínimo de réplicas sincronizadas no cluster. Não há ordenação global entre partições.
- **Confirmação** de publicação significa que o broker aceitou os dados nas condições configuradas. Não comprova que o consumidor executou a operação. O prazo de publicação é de dez segundos. Após timeout ou desconexão, retente com o mesmo ID. Não há garantia de efeito único entre banco e broker.
- **Contadores** de `snapshot()` são locais ao processo. Incluem eventos publicados, consumidos, falhas, retentativas, rejeições e estado de encerramento. Para filas pendentes e lag por partição, consulte as métricas do broker.

Para provisionar recursos, chame `bus.destination(tenant, topic, group)?` e `bus.dead_destination(tenant, topic, group)?`. O nome base é `<prefixo>.events.v1.<digest>`. O digest é SHA-256 hexadecimal minúsculo do texto ASCII `tenant:topic:group`. Os dois-pontos separam os campos sem ambiguidade. A fila RabbitMQ e o ID de grupo Kafka usam o digest completo. O tópico Kafka usa o digest de `tenant:topic:`, com o último campo vazio, para compartilhar o log entre os grupos. A quarentena de cada grupo usa o digest completo e o sufixo `.dead`.

## Testes de integração

Use um Kafka descartável em rede de teste, sem TLS e com criação automática de tópicos, ou um vhost RabbitMQ descartável. Os testes deixam filas e tópicos com prefixos aleatórios. Defina `ARARA_KAFKA_TEST_BROKERS` ou `ARARA_RABBITMQ_TEST_URL` conforme o comando.

```sh
cargo test --locked -p arara --no-default-features --features durable --test durable
cargo test --locked -p arara --no-default-features --features durable --test durable -- --ignored kafka_live
cargo test --locked -p arara --no-default-features --features durable --test durable -- --ignored rabbitmq_live
```

Os [testes](../../tests/durable.rs) publicam sem consumidor, fecham o produtor, interrompem o consumo sem ACK e verificam a reentrega do mesmo ID por outro cliente. Conferem também grupos independentes, dois tenants e o conteúdo físico da quarentena.
