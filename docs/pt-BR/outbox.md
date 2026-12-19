# Transactional Outbox

[English](../outbox.md) · **Português (Brasil)** · [Todos os guias](README.md)

O objetivo é manter a gravação de negócio e o registro do evento na mesma transação SQL. Se o processo cair após o commit, outro processo poderá consultar a pendência. Uma resposta HTTP de sucesso confirma a gravação no banco. A entrega a Kafka ou RabbitMQ acontece separadamente.

## Ativar nas APIs da CLI

A CLI 0.9 habilita a feature `platform` por padrão nos projetos gerados. O fluxo de outbox depende de `ARARA_OUTBOX=1`. Configure o banco e os tenants como faria para o [CRUD](cli.md). Use uma janela exclusiva de implantação para o DDL, especialmente no Oracle, onde a criação de objetos pode confirmar a transação.

```sh
export ARARA_OUTBOX=1
cargo run -- plan
cargo run -- migrate
```

Confira o plano antes do segundo comando. Cada schema recebe `arara_outbox`, o índice `arara_outbox_due` e a tabela de recibos `arara_inbox`. Os comandos de migração dispensam acesso ao broker. Mantenha a opção ativa em todas as réplicas que processam escritas. O comando `serve` recusa tabelas pendentes e configuração sem destino.

```sh
export ARARA_DURABLE_BACKEND=rabbitmq
export ARARA_DURABLE_PREFIX=loja-prod
# Exporte ARARA_RABBITMQ_URL a partir de uma fonte de segredos.
cargo run -- serve
```

Para Kafka, defina `ARARA_DURABLE_BACKEND=kafka` e configure `ARARA_KAFKA_BROKERS`. Consulte o [barramento persistente](durable.md) para credenciais, grupos e criação de tópicos. Use exatamente o mesmo broker, prefixo e grupos em todos os processos de um conjunto de outboxes. Antes de trocar o destino, drene ou reconcilie as pendências.

Cada criação, alteração e exclusão do CRUD grava um evento usando o tenant já autorizado. Sem multi-tenancy, o tenant é `default`. Uma atualização sem registro não gera evento. O tópico é o caminho da coleção sem a barra inicial. O exemplo mostra a diferença entre o identificador do evento e o do recurso.

```json
{
  "id": "5c0a57b2f791483da76f1c903fad1c56",
  "tenant": "acme",
  "topic": "produtos",
  "data": { "resource": "produtos", "event": "created", "id": 42 }
}
```

O campo `event` assume `created`, `updated` ou `deleted`. A integração preserva os canais locais, WebSocket, SSE e o [Redis Pub/Sub](events.md) da versão anterior. Eles continuam recebendo uma notificação de alteração após o commit, sem o ID. Não há confirmação distribuída desses canais pelo worker. O cache é invalidado depois da transação.

## Usar fora da CLI

Ative `outbox` e o driver `postgres` ou `oracle`. O método `Outbox::new(db, tenant, schema)` aceita um schema previamente autorizado ou `None`. Observe a separação do DDL da operação de negócio.

```rust
use arara::{durable::Event, orm::{Database, Error}, outbox::Outbox};
use serde_json::json;

let fila = Outbox::new(db.clone(), "acme", Some("loja_a"))?;
// Fora da requisição, em uma etapa exclusiva de migração.
fila.migrate().await?;
// Na requisição, use o mesmo tx para todos os comandos.
fila.transaction(async |tx| {
    let salvo = tx.model::<Pedido>().create(&pedido).await?;
    let evento = Event::new("acme", "pedidos", json!({"id": salvo.id}))
        .map_err(|_| Error::Invalid("evento de pedido inválido"))?;
    fila.enqueue(tx, &evento).await
}).await?;
```

Também é possível passar a `enqueue` uma transação já aberta no mesmo banco e schema. Reaproveite a transação recebida, inclusive em savepoints. Uma falha ao inserir o evento invalida o nível transacional. O envelope usa JSONB em PostgreSQL. No Oracle 19c o limite do mapeamento de JSON é de 4.000 bytes para o envelope inteiro. Use uma referência ao recurso para eventos grandes.

Para publicar continuamente, guarde o retorno de `Dispatcher::spawn(vec![fila], bus.clone())?` até o término do servidor. Encerre o dispatcher com `shutdown().await` antes de desligar o barramento. Em um processo próprio, `dispatch_once(&bus)` tenta enviar um evento. O método `dispatch_with` aceita uma função de envio que deve retornar sucesso somente após confirmação do transporte.

## Recuperação e duplicatas

1. O worker procura um evento elegível com `FOR UPDATE SKIP LOCKED`, reserva por 30 segundos usando o relógio do banco e confirma a transação de reserva. Assim, a conexão fica livre durante a chamada ao broker.
2. A publicação tem prazo de 15 segundos. O worker confirma a mudança de estado apenas se ainda possuir a mesma reserva. Uma confirmação tardia jamais sobrescreve o resultado de uma reserva mais recente.
3. Falhas de entrega repetem a operação com o mesmo ID. O intervalo começa em um segundo, dobra a cada tentativa e fica limitado a 300 segundos. A 12ª falha leva o evento a `dead`. Um envelope inválido vai diretamente a esse estado.
4. Se o processo cair depois da confirmação do broker e antes da atualização no banco, o evento pode ser publicado novamente. Reservas expiradas voltam a ser elegíveis. Processos concorrentes e retentativas podem alterar a ordem das entregas.

Para efeitos no banco do consumidor, use `fila.consume_once("estoque", &evento, async |tx| { ...; Ok(()) }).await?`. A chave única associa tenant, consumidor e ID do evento. A primeira transação bem-sucedida grava o recibo na mesma conexão do efeito. Uma duplicata retorna `Ok(false)` e dispensa repetir o efeito. O consumidor pode confirmar o transporte nos dois casos de sucesso. Em caso de erro, o recibo sofre rollback e o broker pode reenviar. Mantenha nomes de consumidores estáveis e nunca reutilize um ID para outro evento. Efeitos externos, como chamadas de pagamento, precisam de idempotência no próprio destino.

## Operação

| Código SQL | Campo em `snapshot()` | Significado |
| --- | --- | --- |
| 0 | `pending` | Aguardando a primeira tentativa ou reativado |
| 1 | `retrying` | Aguardando o próximo horário após erro |
| 2 | `published` | Confirmação de publicação persistida |
| 3 | `dead` | Intervenção necessária |
| 4 | `delivering` | Reserva em andamento ou expirada aguardando retomada |

A consulta do [Arara Admin](admin.md) agrega os tenants configurados. Depois de corrigir a causa das falhas, um operador com os papéis de cliente `arara:admin:write` e `arara:outbox:retry` pode confirmar o reprocessamento no painel. A ação usa `POST /admin/api/outbox/retry` com o cabeçalho `X-Arara-Confirm: retry-dead` e invoca `Dispatcher::retry_dead` para todos os tenants e mantém os IDs. Cada schema é atualizado de forma independente. Use `Outbox::retry_dead` para um único tenant em código próprio. O reprocessamento da outbox é independente da fila de falhas do consumidor.

Os registros e recibos não são removidos automaticamente. Defina retenção conforme o prazo possível de reenvio e a necessidade de auditoria. Apagar um recibo cedo permite repetir o efeito de uma mensagem antiga. Evite incluir segredos ou dados pessoais nos eventos.

## Executar a demonstração

O [exemplo](../../examples/outbox.rs) usa PostgreSQL descartável. Configure a conexão e o broker. O exemplo usa o grupo `default` e aceita os dois transportes.

```sh
export ARARA_DURABLE_GROUPS=default
export ARARA_DURABLE_PREFIX=demo-outbox
cargo build --locked --no-default-features --features outbox,postgres --example outbox
demo=./target/debug/examples/outbox
"$demo" plan
"$demo" migrate
"$demo" create
"$demo" status
"$demo" dispatch
"$demo" consume
"$demo" status
```

O comando `create` grava o pedido sem conectar ao broker. Para testar a recuperação, execute `dispatch` com o broker de teste indisponível. Confira `retrying` em `status`. Restaure a conexão e repita `dispatch` após o prazo da nova tentativa. O comando `consume` processa um evento e grava uma reserva com a proteção de recibo.

Os testes usam schemas PostgreSQL temporários. Configure `ARARA_POSTGRES_URL` e os parâmetros de TLS necessários para um banco de teste com permissão para criar schemas.

```sh
cargo test --locked -p arara --no-default-features --features outbox --lib outbox::
cargo test --locked -p arara --no-default-features --features outbox,postgres --test outbox -- --ignored
```
