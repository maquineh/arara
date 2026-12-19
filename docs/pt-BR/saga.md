# Saga com compensação e retomada

[English](../saga.md) · **Português (Brasil)** · [Todos os guias](README.md)

Use uma saga quando uma operação atravessa serviços com transações independentes. Por exemplo, um pedido pode reservar estoque e tentar receber um pagamento. Se o banco recusar o pagamento sem efetuar o débito, o orquestrador solicita a liberação da reserva. Se a resposta se perder, é preciso confirmar o resultado antes de decidir o que desfazer.

O mesmo fluxo definido com `Saga` e `SagaStore` pode usar um diário compartilhado em PostgreSQL ou Oracle, ou um arquivo SQLite local. As APIs geradas pela CLI incluem as duas opções pela feature `platform`. Configure uma delas para obter `Inject<SagaStore>` em `serve`.

| Modo | Variáveis | Uso |
| --- | --- | --- |
| SQL distribuído | `ARARA_SAGA_SQL=1` e, opcionalmente, `ARARA_SAGA_SCHEMA` | Várias réplicas com o mesmo banco de escrita, schema e versão do fluxo |
| SQLite local | `ARARA_SAGA_PATH` | Uma instância com um arquivo persistente próprio |
| Desligado | Nenhuma das variáveis anteriores | Nenhum diário é registrado automaticamente |

O [Arara Admin](admin.md) recebe os totais por estado e as 20 atualizações mais recentes, sem tenant, ID de negócio, chaves, entrada ou resultados. As réplicas com o mesmo diário SQL observam as mesmas execuções. Somar os totais exibidos em todas elas contaria essas execuções repetidas vezes.

## Coordenar réplicas com PostgreSQL ou Oracle

Configure a [conexão do banco](bancos.md) e um schema existente. O diário usa o mesmo pool e o driver da aplicação. O nome do schema precisa ser um identificador SQL simples de uma configuração de confiança. Se a conta que executa DDL for diferente da usada pela API, especifique o mesmo schema em ambas.

```sh
export ARARA_SAGA_SQL=1
export ARARA_SAGA_SCHEMA=operacoes
cargo run -- plan
```

Revise a criação de `arara_sagas_v2` e do índice `arara_sagas_due_v2`. Aplique o plano uma vez, em uma janela exclusiva. No Oracle, o DDL pode confirmar a transação. A conta da API deve poder ler os metadados e consultar, inserir e atualizar as linhas do diário.

```sh
cargo run -- migrate
cargo run -- serve
```

A configuração SQL e `ARARA_SAGA_PATH` são mutuamente exclusivas. A API em `serve` recusa um plano de migração pendente. Em aplicações próprias, habilite `saga-sql` e o driver `postgres` ou `oracle`, instancie `SagaStore::sql(db.clone(), Some("operacoes"))?` e use `store.plan().await?` e `store.migrate().await?` em seu comando de implantação. A opção `None` usa o schema corrente do banco.

### Reservas, quedas e retomadas

O diário compartilha uma tabela entre os tenants. A chave primária composta por `tenant_id`, `workflow` e `saga_id` separa as execuções. A aplicação deve obter o tenant de uma identidade autorizada e usar um diário separado para cada aplicação e ambiente. A configuração dos schemas do CRUD continua independente.

1. Cada réplica tenta reservar uma execução em uma transação curta com `SELECT ... FOR UPDATE`. Se dois processos iniciarem a mesma identidade ausente, a chave primária decide a criação. O concorrente verifica a linha vencedora após reverter seu `INSERT` ao savepoint.
2. A transação confirma o token exclusivo e a validade da reserva antes de chamar o handler. A conexão do banco fica livre durante o efeito externo. Cada transição exige o mesmo token e uma reserva ainda válida no relógio do banco. Se a gravação for tardia, o processo recebe `Error::LeaseLost`.
3. Se a instância parar, outra pode chamar `recover` após a expiração. A retomada lê o último estado confirmado, repete a etapa incerta com a mesma chave de idempotência e preserva as etapas já confirmadas. As réplicas podem varrer o mesmo lote. A reserva é revalidada para cada candidato.
4. O serviço de destino precisa deduplicar efeitos. Uma falha depois da chamada remota e antes da confirmação no diário pode provocar uma nova entrega. O token da reserva protege o estado no banco. Serviços externos só conhecem a chave de idempotência se o handler a transmitir.

O agendamento de recuperação pertence à aplicação, que conhece as definições do fluxo e os tenants autorizados. Veja [como recuperar execuções](#recuperar-execuções).

### Teste em processos distintos

Use um PostgreSQL descartável. A partir da raiz do Arara, configure `ARARA_POSTGRES_URL` e os parâmetros de TLS. Sem `ARARA_SAGA_SCHEMA`, o exemplo usa o schema corrente.

```sh
export ARARA_SAGA_SQL=1
cargo build --locked --no-default-features --features saga-sql,postgres --example saga_sql
demo="${CARGO_TARGET_DIR:-target}/debug/examples/saga_sql"
"$demo" plan
"$demo" migrate
"$demo" iniciar pedido-42
"$demo" retomar pedido-42
"$demo" retomar pedido-42
```

O [exemplo de SQL](../../examples/saga_sql.rs) simula uma indisponibilidade na confirmação. A primeira chamada termina em `Pending`. O processo seguinte conclui a confirmação sem repetir o cálculo. A segunda retomada devolve `Completed` sem executar os handlers.

## Executar um fluxo de demonstração com SQLite

Na raiz do Arara, use um diretório descartável com acesso restrito. Cada comando abaixo inicia um processo novo.

```sh
export ARARA_SAGA_PATH="$(mktemp -d)/sagas.sqlite"
cargo run --locked --no-default-features --features saga --example saga -- concluir
cargo run --locked --no-default-features --features saga --example saga -- recusar
cargo run --locked --no-default-features --features saga --example saga -- pendente
cargo run --locked --no-default-features --features saga --example saga -- retomar
```

O [exemplo](../../examples/saga.rs) usa arquivos vazios com uma chave única para representar as reservas. `concluir` termina em `Completed`. `recusar` cria a reserva e a remove pela compensação, terminando em `Compensated`. `pendente` preserva a reserva após uma falha transitória de validação. `retomar` executa somente a validação e termina em `Completed`. Repetir `concluir` devolve o resultado anterior sem produzir outra reserva. Para testar novamente desde o início, use outro diretório.

Em um projeto novo da CLI, mantenha as features padrão do projeto e use `cargo run --example saga -- recusar`, por exemplo.

## Contrato de uma etapa

```rust
use arara::saga::{Saga, SagaStore, Status, StepError};
use serde_json::json;

async fn processar(store: &SagaStore) -> Result<Status, arara::saga::Error> {
    let fluxo = Saga::new("pedido-v1")?
        .step(
            "validar",
            |ctx| async move {
                if ctx.input["quantidade"].as_u64().unwrap_or(0) == 0 {
                    return Err(StepError::Reject);
                }
                Ok(json!({"validado": true}))
            },
            |_| async { Ok(()) },
        )?;
    let resultado = store.run(&fluxo, "loja", "pedido-42", json!({"quantidade": 1})).await?;
    Ok(resultado.status)
}
```

Use `Saga::step(nome, acao, compensacao)` para cada etapa em ordem. O orquestrador grava o resultado de cada ação confirmada antes de chamar a próxima. A compensação recebe em `ctx.outputs[nome]` o resultado original da sua ação, por exemplo um ID de reserva. O orquestrador remove esse resultado depois que a compensação é confirmada. Uma etapa sem efeitos, como a validação acima, pode usar uma compensação vazia.

| Resultado da ação | Decisão |
| --- | --- |
| `Ok(valor)` | Grava o valor JSON e avança. Depois da última etapa o estado é `Completed` |
| `Err(StepError::Reject)` | A operação foi recusada sem produzir efeito. Desfaz as ações já confirmadas na ordem inversa. O resultado indica `rejected_step` e, ao final, `Compensated` |
| `Err(StepError::Retry)`, timeout ou pânico recuperável | Preserva as ações anteriores em `Pending`. A próxima tentativa usa a mesma chave. Antes de rejeitar, confirme se a tentativa anterior produziu efeito |
| Erro, timeout ou pânico durante a compensação | Interrompe em `Failed` e preserva o ponto de retomada. Inspecione o efeito e use `resume` para repetir a compensação pendente |

`Ok(Outcome)` informa o estado registrado. Verifique `outcome.status == Status::Completed` para confirmar o sucesso de negócio. O campo `steps_done` do painel conta as ações ainda confirmadas, diminuindo durante as compensações.

## Idempotência e concorrência

- Use como identidade o tenant já autorizado, um nome de fluxo versionado e um ID estável da operação. A combinação é única no diário. Repetir `run` devolve o estado persistido. Durante uma execução ativa, a chamada concorrente recebe `Error::Busy`. Alterar a entrada ou a sequência de nomes para a mesma identidade gera `Error::Conflict`.
- `ctx.idempotency_key` depende da identidade, do nome da etapa e do sentido da chamada. As tentativas de uma ação compartilham a chave. A compensação tem uma chave própria. Passe-a ao serviço de destino e grave a chave e o resultado na mesma transação que produz o efeito. Inclua o ambiente na identificação do fluxo se os ambientes compartilham o destino.
- A reserva usa uma transação curta em cada backend. O handler executa fora dela. Se o processo cair depois do efeito externo e antes do registro, a mesma chamada pode ocorrer novamente. O diário rejeita a gravação tardia depois que outra execução assume a reserva, mas apenas o serviço de destino consegue deduplicar o efeito externo.
- Ações e compensações têm prazo padrão de 30 segundos. `Saga::timeout` aceita de 1 ms a 1 h. Uma reserva vale pelo prazo em segundos inteiros mais seis segundos e é renovada em cada transição. Os handlers devem devolver o controle ao Tokio. Trabalho destacado ou uma requisição remota pode sobreviver ao timeout.

## Recuperar execuções

Registre a definição original no processo responsável pela retomada. Use `store.resume(&fluxo, tenant, id).await?` para retomar uma execução específica sem aguardar o intervalo de nova tentativa. A reserva de uma execução ativa continua valendo. Um fluxo em estado terminal retorna seus resultados sem repetir efeitos.

Para reprocessar um lote após reiniciar, execute `store.recover(&fluxo, tenant, 25).await?`. O método seleciona de 1 a 100 execuções por chamada. Inclui reservas expiradas em `Running` ou `Compensating` e ações em `Pending` com nova tentativa liberada. O intervalo entre tentativas cresce de 1 até 256 segundos. O retorno informa quantas execuções terminaram, foram compensadas, ficaram pendentes, falharam ou estavam ocupadas. A recuperação automática deixa `Failed` para intervenção explícita.

A aplicação escolhe quando varrer o diário e quais tenants atender. Uma tarefa [Cron](cron.md) pode repetir a varredura periodicamente. Preserve o código de cada versão até terminar as execuções pendentes.

## Armazenamento e limites

`SagaStore::open(caminho).await?` cria o arquivo e a tabela `arara_sagas_v1` se necessário. A configuração exige um arquivo local gravável. Em contêineres, use disco persistente e um único proprietário por diário. Bancos locais de pods diferentes não deduplicam chamadas entre si. Para operar com vários pods, use o diário SQL compartilhado. Ao migrar de SQLite, conclua ou reconcilie as execuções existentes e preserve o histórico de deduplicação. A troca de configuração não importa o diário anterior.

O diário armazena entrada e resultados em texto JSON. No PostgreSQL, usa `TEXT`. No Oracle, usa `CLOB` com binds de até 4.000 bytes em fronteiras UTF-8. Proteja o banco ou diretório, inclusive os backups. Use identificadores opacos em lugar de credenciais ou dados pessoais. Registros terminais continuam no banco para deduplicação. Planeje a retenção considerando possíveis reentregas e monitore o espaço disponível.

Cada fluxo aceita até 64 etapas com nomes únicos. Identificadores e nomes usam de 1 a 128 letras ASCII, dígitos, ponto, hífen ou sublinhado. A entrada e o resultado de cada etapa têm limite individual de 64 KiB e precisam caber no limite de aninhamento do JSON do diário. Uma saída inválida gera `Error::Payload` e preserva `Pending`. Corrija o adaptador para devolver uma referência compacta ao efeito já produzido antes de retomar.

## Validação

O [teste SQL](../../tests/saga_sql.rs) abre pools independentes e força a expiração de uma reserva com a primeira execução ainda ativa. Confere rejeição da gravação tardia, isolamento entre tenants, recuperação concorrente, reexecução de uma compensação e carga JSON maior que 4.000 bytes.

```sh
cargo test --locked -p arara --no-default-features --features saga --test saga
cargo test --locked -p arara --no-default-features --features saga-sql --lib saga::store::sql
```

Para o teste com banco, escolha um dos comandos a seguir. Exige uma conta de teste com DDL. PostgreSQL cria e remove um schema aleatório. No Oracle, use Oracle Client e um schema **exclusivo, vazio e descartável** com quota. O teste cria e remove a tabela do diário nesse schema.

```sh
ARARA_ORM_TEST=1 cargo test --locked -p arara --no-default-features --features saga-sql,postgres --test saga_sql -- --ignored postgres
ARARA_ORM_TEST=1 cargo test --locked -p arara --no-default-features --features saga-sql,oracle --test saga_sql -- --ignored oracle
```
