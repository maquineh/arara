# Event Bus distribuído

[English](../events.md) · **Português (Brasil)** · [Todos os guias](README.md)

O barramento da feature `events` usa Redis Pub/Sub para distribuir notificações entre réplicas. Cada processo mantém um [EventHub](realtime.md) para WebSocket, SSE e assinaturas Rust. As mensagens recebidas do Redis entram no hub e nunca voltam ao barramento.

Para manter eventos após desconexões e reinícios, use o [Event Bus persistente](durable.md) com Kafka ou RabbitMQ. É possível combinar a [Outbox](outbox.md) para as entregas de negócio e o Redis Pub/Sub para atualização da interface em tempo real.

## Teste em dois terminais

Use um Redis de desenvolvimento. Nos dois terminais, configure o mesmo servidor e o mesmo prefixo.

```sh
export ARARA_EVENT_BUS_URL=redis://127.0.0.1:6379
export ARARA_EVENT_BUS_PREFIX=loja-dev
```

Na raiz do framework, inicie o [consumidor](../../examples/events.rs) e aguarde a mensagem de prontidão.

```sh
cargo run --locked --no-default-features --features events --example events -- ouvir
```

No segundo terminal, publique um pedido. O consumidor deve exibir `Pedido criado #42`.

```sh
cargo run --locked --no-default-features --features events --example events -- enviar
```

## Configuração e isolamento

| Variável | Comportamento |
| --- | --- |
| `ARARA_EVENT_BUS_URL` | Aceita `redis://` ou `rediss://`. Sem ela, `EventBus::from_env` devolve `Ok(None)`. O cache e o limitador usam configuração independente. |
| `ARARA_EVENT_BUS_PREFIX` | O comando `serve` usa o nome da aplicação. `EventBus::from_env` usa `arara`. Escolha um prefixo exclusivo por aplicação e ambiente. |

Cada mensagem usa um canal `<prefixo>:events:v1:<tenant>:<tópico>`. Os três nomes aceitam de 1 a 128 caracteres ASCII entre letras, números, ponto, hífen e sublinhado. O limite de 256 KiB inclui todo o envelope JSON. O hub recebe somente o campo `data`. O campo `origin` identifica a instância que já fez a entrega local.

Redis Pub/Sub compartilha canais entre bases lógicas do mesmo servidor. Use o mesmo prefixo somente entre réplicas de confiança, com o mesmo mapeamento de tenants. Restrinja a credencial aos canais desse prefixo, com permissões de publicação, assinatura por padrão e ping, e prefira `rediss://` entre hosts. Todas as réplicas desse grupo podem ler e publicar em todos os seus tenants. O barramento não autentica usuários.

## Uso no servidor

Crie um barramento por hub compartilhado e publique após o commit. O construtor espera a confirmação da assinatura no Redis. A configuração explícita de um servidor indisponível falha na inicialização. O exemplo abaixo usa o tenant `acme` para ilustrar uma identidade já autorizada.

```rust
use arara::{events::EventBus, realtime::EventHub};
use serde::{Serialize, Deserialize};

#[derive(Serialize, Deserialize)]
struct Pedido { id: u64 }

async fn exemplo() -> Result<(), Box<dyn std::error::Error>> {
    let hub = EventHub::from_env()?;
    let bus = EventBus::from_env(hub.clone()).await?
        .ok_or("configure ARARA_EVENT_BUS_URL")?;
    let mut eventos = bus.subscribe::<Pedido>("acme", "pedido.criado")?;
    bus.publish("acme", "pedido.criado", Pedido { id: 42 }).await?;
    let pedido = eventos.recv().await?;
    println!("Pedido {}", pedido.id);
    bus.shutdown().await;
    Ok(())
}
```

O método `hub.router("pedido.criado")` oferece `/events` e `/ws` para o mesmo tópico. O middleware deve injetar o `StreamScope` autorizado. Os canais do CRUD continuam exigindo acesso de leitura e, em modo multi-tenant, o papel do tenant solicitado. Um ticket emitido pelo processo A precisa ser usado na própria réplica A. Use afinidade de sessão quando o cliente usa tickets.

## Falhas e encerramento

- Uma publicação válida chega ao hub local antes de tentar o Redis. Se o Redis não responder em 500 ms ou a conexão falhar, o método devolve `EventError::Unavailable`. A entrega remota é incerta. Repetir a publicação pode duplicar eventos. Uma confirmação do Redis não comprova o consumo pelo cliente.
- Durante uma queda, a assinatura reconecta com espera progressiva entre 100 ms e 10 s. Há um ping a cada 15 s. O Redis não conserva histórico de Pub/Sub. Releia o estado autorizado ao reconectar, ao observar `RecvError::Lagged` ou ao detectar perda de eventos. Para trabalho que exija confirmação, use [jobs com RabbitMQ](jobs.md).
- `snapshot()` mostra estado da assinatura, publicações confirmadas, eventos remotos aceitos, falhas de transporte, envelopes rejeitados e reconexões. Não inclui dados de usuários.
- `shutdown().await` encerra a escuta de todos os clones e bloqueia novas publicações no barramento. O último clone descartado também cancela a escuta. Assinaturas já abertas no hub local continuam independentes.

## Verificação

Os testes de integração usam uma instância descartável do Redis. O teste de reconexão interrompe as duas conexões de uma réplica por meio de um proxy TCP local.

```sh
ARARA_REDIS_TEST_URL=redis://127.0.0.1:6379 \
  cargo test --locked -p arara --no-default-features --features events \
  --lib events::tests::redis_live -- --ignored
```

O [teste de ponta a ponta](../../tests/distributed_e2e.py) abre quatro conexões SSE na API gerada, alterna escritas entre duas réplicas e verifica dez entregas em dois tenants. Usa os mesmos schemas migrados e credenciais de teste do [teste de canais](../../tests/streams_e2e.py), além do Redis.
