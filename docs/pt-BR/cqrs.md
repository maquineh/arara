# CQRS e Event Sourcing

[English](../cqrs.md) · **Português (Brasil)** · [Todos os guias](README.md)

O módulo `arara::cqrs` separa as decisões de um agregado das consultas sobre um modelo de leitura. Cada fluxo pertence a um tenant e registra fatos em ordem crescente de versão. O comando `Reservar(5)` pode ser recusado por falta de estoque. O fato `Reserva { quantidade: 5 }` registra uma decisão já tomada e pode ser reaplicado para reconstruir o saldo.

## Testar em PostgreSQL

Configure uma base de desenvolvimento vazia com as [variáveis de conexão](bancos.md). Na raiz do framework, use o [exemplo de estoque](../../examples/cqrs.rs). O exemplo usa o tenant `loja` e o fluxo `produto-42`. Cada invocação inicia um processo independente e usa o mesmo histórico no banco.

```sh
estoque() {
  cargo run --locked --no-default-features --features cqrs,postgres --example cqrs -- "$@"
}
estoque plan
```

Revise o plano antes de aplicar as mudanças. Os dois argumentos de `entrada` e `reserva` são a versão esperada e a quantidade.

```sh
estoque migrate
estoque entrada 0 12
estoque reserva 1 5
estoque consulta
estoque projetar
estoque entrada 2 4
estoque consulta
estoque reconstruir
estoque historico
```

| Etapa | Resultado esperado |
| --- | --- |
| Entrada de 12 e reserva de 5 | Versão 2, saldo de 7 |
| Primeira consulta | `None` porque a projeção ainda não foi criada |
| `projetar` | 12 recebidas, 5 reservadas, checkpoint na versão 2 |
| Entrada de 4 e nova consulta | O saldo passa para 11. A consulta ainda mostra a versão 2 |
| `reconstruir` | 16 recebidas, 5 reservadas, checkpoint na versão 3 |
| `historico` | Os três fatos em ordem, sem executar comandos novamente |

Tente `estoque reserva 3 12` para verificar a recusa por saldo insuficiente. Use `estoque entrada 1 1` para provocar um conflito de versão. O fluxo permanece na versão 3 após as duas chamadas.

## Ativar em um projeto gerado

A [CLI](cli.md) inclui `cqrs` na feature `platform`. Defina `ARARA_EVENT_STORE=1` em `plan`, `migrate` e `serve`. Revise as migrations de cada schema e execute a aplicação com o driver de [PostgreSQL ou Oracle](bancos.md) escolhido.

```sh
export ARARA_EVENT_STORE=1
cargo run -- plan
# Confira o SQL antes de aplicar.
cargo run -- migrate
cargo run -- serve
```

A integração registra `Inject<EventStores>` para os handlers da aplicação. No modo de tenant único também registra `Inject<EventStore>` para `default`. Com [multi-tenancy](tenants.md), valide primeiro o token e o papel de operação, resolva o tenant com `Tenants::resolve` e use `stores.get(tenant.id())`. O registro seleciona uma configuração conhecida. Ele não verifica permissões por conta própria.

Para um servidor independente, habilite `cqrs,postgres` ou `cqrs,oracle` e construa `EventStore::new(db.clone(), "acme", Some("loja_a"))?` com um schema autorizado. Sem schema explícito, passe `None`. Use `plan().await?` e `migrate().await?` fora da inicialização normal. O DDL de Oracle pode confirmar a transação implicitamente.

| Tabela | Conteúdo | Uso pela aplicação |
| --- | --- | --- |
| `arara_streams` | Versão mais recente de cada fluxo | Leitura, criação e atualização condicional |
| `arara_events` | ID, tenant, fluxo, versão, horário e evento em JSON | Leitura e inserção |
| `arara_views` | Nome da projeção, estado e versão aplicada | Leitura, criação e atualização condicional |

Separe as permissões de implantação das permissões da aplicação. Para manter o histórico imutável também no banco, conceda apenas `SELECT` e `INSERT` sobre `arara_events` ao usuário de execução. A ativação prepara o armazenamento e a injeção. Cada aplicação define seus comandos e projeções. O CRUD gerado mantém seu próprio modelo de persistência.

## Escrever, projetar e consultar

Implemente `Aggregate` com o estado inicial em `Default`. `decide` recebe um comando e devolve fatos ou `Error::Rejected`. `apply` transforma o estado usando um fato confirmado. Mantenha ambas as funções determinísticas. Registre nos eventos os valores calculados no momento da decisão, como preço ou taxa. A reconstrução deve aplicar os mesmos valores mesmo que a tabela de preços tenha mudado.

O trecho usa os tipos do exemplo de estoque.

```rust
let fluxo = "produto-42";
let confirmado = store.execute::<Estoque>(fluxo, 0, Comando::Receber(12)).await?;
assert_eq!(confirmado.version, 1);

let saldo = store.load::<Estoque>(fluxo).await?;
assert_eq!(saldo.state.saldo, 12);

let atualizado = store.project::<Resumo>(fluxo).await?;
let consulta = store.query::<Resumo>(fluxo).await?.unwrap();
assert_eq!(consulta.version, atualizado.version);
```

- `execute` lê uma versão estável do histórico, reidrata o agregado e valida os novos fatos antes de gravá-los. `append` aceita fatos já decididos e deve ficar restrito ao código de domínio confiável.
- A versão inicial é zero. Na primeira gravação a chave primária arbitra criações concorrentes. Nos demais comandos o banco só atualiza a versão se ela ainda coincidir com a esperada. A mudança de versão e o lote de eventos usam a mesma transação. Se ocorrer `Error::Conflict`, releia o estado e reavalie a intenção antes de repetir.
- `read::<Fato>(fluxo, cursor, limite)` devolve os eventos posteriores ao cursor. Comece em zero e avance para a última versão lida. A ordem vale dentro do fluxo. O instante `recorded_ms` vem do relógio da aplicação e serve como informação de registro.
- `project` processa os fatos posteriores ao checkpoint até a versão observada no início da leitura. Agende essa operação na aplicação ou em uma tarefa [Cron](cron.md). `query` consulta apenas o estado materializado. Compare a versão retornada com a da escrita para decidir se precisa aguardar a atualização.
- `rebuild` começa do estado inicial e substitui o modelo anterior somente ao final. Uma lacuna na sequência ou um erro de projeção preserva a leitura anterior. Projeções concorrentes verificam o checkpoint ao salvar. Em `Error::ProjectionConflict`, repita a sincronização a partir do novo checkpoint.
- Nomeie as projeções por versão, como `resumo-v1`. Para implantar uma representação incompatível, reconstrua `resumo-v2` e mude as consultas após validar a nova versão. O contrato de eventos deve continuar capaz de decodificar todos os fatos históricos.

## Publicar com a Outbox

Com as features `cqrs` e `outbox`, use `execute_with` ou `append_with` para adicionar uma mensagem à [Outbox](outbox.md) no mesmo commit. O exemplo abaixo assume o comando de entrada do exemplo, que decide um único fato. O `store` e a `queue` devem ser construídos com o mesmo banco, tenant e schema.

```rust
use arara::{durable::Event, orm};

let fluxo = "produto-42";
let versao = 0;
let id = store.event_id(fluxo, versao + 1)?;
store.execute_with::<Estoque>(
    fluxo, versao, Comando::Receber(12),
    async |tx, fatos| {
        let mut evento = Event::typed(store.tenant(), "estoque", &fatos[0])
            .map_err(|_| orm::Error::Invalid("evento de estoque inválido"))?;
        evento.id = id;
        queue.enqueue(tx, &evento).await
    },
).await?;
```

Se a gravação na Outbox falhar, o comando e seus eventos são revertidos juntos. Para lotes, use um ID por versão, em ordem. Cada ID deriva do tenant, nome do fluxo e posição. Mantenha os destinos e prefixos do broker separados por aplicação e ambiente. Use o [barramento persistente](durable.md) fora da transação, com deduplicação no consumidor.

## Limites e validação

- Nomes de tenant, fluxo e projeção aceitam de 1 a 128 caracteres ASCII entre letras, números, `.`, `_` e `-`. As regras da configuração de tenants da API são mais restritas.
- Cada escrita e página aceita de 1 a 128 eventos. Um registro JSON, incluindo o envelope `{"data":...}`, pode ter até 4.000 bytes no Oracle e 65.536 bytes no PostgreSQL. O limite também se aplica à projeção materializada.
- O modelo de leitura é por fluxo. Não há ordenação global entre agregados. O custo de reidratação de um agregado cresce com o número de eventos, lidos em páginas. Dimensione os fluxos e o período das atualizações conforme o volume.
- A versão esperada evita sobrescritas concorrentes. Se perder a resposta após o commit, confira o resultado antes de reenviar uma operação com uma versão mais recente.

Os [testes](../../tests/cqrs.rs) usam schemas descartáveis. O roteiro PostgreSQL exige permissão de criação de schemas. A variante Oracle exige um schema de teste dedicado, Oracle Client e permissões de DDL. Ela mantém as tabelas e os registros para inspeção.

```sh
cargo test --locked -p arara --no-default-features --features cqrs --lib cqrs
cargo test --locked -p arara --all-features --test cqrs -- --ignored postgres --test-threads=1
ARARA_CQRS_ORACLE_TEST=1 cargo test --locked -p arara --no-default-features --features cqrs,oracle --test cqrs -- --ignored oracle
```
