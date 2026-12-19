# Jobs com RabbitMQ

[English](../jobs.md) · **Português (Brasil)** · [Todos os guias](README.md)

Habilite a feature `jobs` no Arara para publicar tarefas assíncronas e executá-las em outro processo. O [exemplo de recibos](../../examples/jobs.rs) também faz parte dos projetos criados com `arara new`. O worker verifica o ID do pedido e informa que processou a tarefa. Implemente a geração do recibo no handler antes de usar esse exemplo em produção.

## Testar com o broker

Defina as mesmas variáveis de ambiente no produtor e no worker.

| Variável | Valor |
| --- | --- |
| `ARARA_RABBITMQ_URL` | URL AMQP 0-9-1 com o virtual host codificado. Exemplo local com dados fictícios, `amqp://usuario:senha@127.0.0.1:5672/%2f` |
| `ARARA_RABBITMQ_QUEUE` | Nome da fila, por exemplo `loja.recibos.v1`. O padrão da biblioteca é `arara.jobs` |

Use um virtual host de testes com permissão para declarar as filas e consumir e publicar mensagens. Em uma rede externa, use `amqps://` com TLS nativo, uma cadeia confiável e um certificado válido para o nome do servidor. Forneça as credenciais pelo gerenciador de segredos. Evite expor o corpo de mensagens e a URL em logs ou ativar rastreamento detalhado do driver para dados reais.

No primeiro terminal, inicie o worker.

```sh
cargo run --features jobs --example jobs -- work
```

No segundo, publique a tarefa de exemplo. Confira o mesmo ID nos dois terminais.

```sh
cargo run --features jobs --example jobs -- publish loja_a 42
```

Com o Compose do projeto gerado e as variáveis do README já configuradas, a alternativa é usar o perfil `jobs`.

```sh
docker compose --profile jobs up -d worker
docker compose --profile jobs run --rm worker publish loja_a 42
docker compose --profile jobs logs worker
```

## Publicar pelo serviço

A fila é tipada. O produtor precisa de `Serialize` e o worker de `DeserializeOwned` para o corpo. Use uma fila para cada contrato de tarefa. Construa a fila uma vez na inicialização com `JobQueue::<GerarRecibo>::from_env().await?`. Registre a instância com `app.service(queue)` e extraia `Inject<JobQueue<GerarRecibo>>` no controller. Cada clone usa a mesma conexão. O exemplo abaixo pressupõe que a aplicação já autorizou o pedido no tenant correto.

```rust
use arara::{Inject, jobs::{JobError, JobQueue}};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GerarRecibo {
    pedido_id: i64,
}

async fn enfileirar(
    queue: Inject<JobQueue<GerarRecibo>>,
    tenant: &str,
    pedido_id: i64,
) -> Result<(), JobError> {
    let id = format!("recibo-{pedido_id}");
    queue.publish_with_id(&id, tenant, GerarRecibo { pedido_id }).await
}
```

O contrato JSON possui `id`, `tenant`, `attempt` e `payload`. O tamanho máximo do envelope é 1 MiB. O nome da fila, o ID e o tenant aceitam letras e números ASCII, ponto, hífen e sublinhado, de 1 a 128 bytes. O nome da fila principal não pode começar com `amq.` nem terminar em `.dead`. O método `publish` gera um ID aleatório. Quando precisar repetir uma publicação de resultado incerto, use `publish_with_id` com a mesma chave da operação.

**O tenant é contexto fornecido pelo produtor.** Derive-o da identidade autorizada na API. No consumidor, permita somente tenants conhecidos, confira a autorização da operação e resolva o schema por um mapeamento de confiança. Nunca use o campo da mensagem diretamente em SQL. Uma fila compartilhada pressupõe que os produtores têm permissão para publicar nesse conjunto de tenants. Para isolamento por broker, separe os virtual hosts, credenciais e permissões.

## Entrega, falhas e encerramento

A conexão declara duas filas duráveis, a principal e a de falhas com sufixo `.dead`. As publicações são persistentes e usam `mandatory` e confirmações do broker. Uma devolução por ausência de rota gera `JobError::Unconfirmed`. A confirmação de publicação indica aceitação pelo broker. O resultado do trabalho fica a cargo da aplicação.

Cada worker usa um canal com prefetch 1. Execute mais processos para aumentar o paralelismo. O worker classifica cada entrega antes de enviar o ACK.

| Resultado do handler | Próxima ação |
| --- | --- |
| `Ok(())` | Envia ACK da mensagem |
| `Err(HandlerError::Retry)` | Aguarda 200 ms na primeira falha e 400 ms na segunda. Republica na fila principal com o mesmo ID e tenant e incrementa `attempt` |
| Terceira falha ou `Err(HandlerError::Reject)` | Encaminha o envelope original da tentativa à fila `.dead` como `arara.failed` |
| JSON inválido ou incompatível com o tipo | Envia os bytes originais para `.dead` como `arara.invalid` sem invocar o handler |

O worker confirma a entrega original somente após a confirmação da republicação. Se a transferência falhar, encerra o canal e devolve um erro. Ao recuperar o broker, reinicie o worker com um supervisor. O consumo não se reconecta automaticamente. A conexão e as operações de publicação têm prazo de dez segundos. A aplicação deve estabelecer seus próprios limites para o trabalho de negócio. `work` aguarda o handler em andamento antes de atender ao sinal de encerramento. O exemplo aceita Ctrl+C e, em Unix, SIGTERM. Pare os workers antes de chamar `close`, que encerra a conexão de todos os clones.

**A entrega pode se repetir.** Uma falha após o efeito de negócio e antes do ACK pode gerar nova entrega da mesma tentativa. Torne o consumo idempotente, por exemplo gravando `(tenant, id)` sob uma restrição única na mesma transação da alteração. As três tentativas limitam os retornos `Retry` do handler. Elas não limitam reentregas causadas pela perda de conexão. Para coordenar SQL e publicação, grave uma outbox na transação SQL e publique a partir dela. O módulo não implementa uma transação distribuída.

## Reproduzir o teste

Em um vhost descartável, configure `ARARA_RABBITMQ_TEST_URL` e execute na raiz do framework. O teste cria e remove filas com nome aleatório, simula uma rota de falha ausente e confere a reentrega.

```sh
cargo test --locked -p arara --no-default-features --features jobs --lib jobs::
cargo test --locked -p arara --no-default-features --features jobs --lib rabbitmq_live -- --ignored
```

Consulte a documentação do RabbitMQ sobre [confirmações de publicação e consumo](https://www.rabbitmq.com/docs/confirms) e [confiabilidade](https://www.rabbitmq.com/docs/reliability).
