# Saga com compensação e retomada

Use uma saga quando uma operação atravessa serviços com transações independentes. Por exemplo, um pedido pode reservar estoque e tentar receber um pagamento. Se o banco recusar o pagamento sem efetuar o débito, o orquestrador solicita a liberação da reserva. Se a resposta se perder, é preciso confirmar o resultado antes de decidir o que desfazer.

A feature `saga` fornece `Saga` para definir as etapas e `SagaStore` para persistir o andamento em um diário SQLite local. As APIs geradas pela CLI incluem essa feature através de `platform`. Configure `ARARA_SAGA_PATH` para compartilhar o diário via `Inject<SagaStore>` em `serve`. Com [Arara Admin](admin.md) habilitado, o painel recebe os totais por estado e as 20 atualizações mais recentes, sem tenant, ID de negócio, chaves, entrada ou resultados das etapas.

## Executar e interromper um fluxo de demonstração

Na raiz do Arara, use um diretório descartável com acesso restrito. Cada comando abaixo inicia um processo novo.

```sh
export ARARA_SAGA_PATH="$(mktemp -d)/sagas.sqlite"
cargo run --locked --no-default-features --features saga --example saga -- concluir
cargo run --locked --no-default-features --features saga --example saga -- recusar
cargo run --locked --no-default-features --features saga --example saga -- pendente
cargo run --locked --no-default-features --features saga --example saga -- retomar
```

O [exemplo](../examples/saga.rs) usa arquivos vazios com uma chave única para representar as reservas. `concluir` termina em `Completed`. `recusar` cria a reserva e a remove pela compensação, terminando em `Compensated`. `pendente` preserva a reserva após uma falha transitória de validação. `retomar` executa somente a validação e termina em `Completed`. Repetir `concluir` devolve o resultado anterior sem produzir outra reserva. Para testar novamente desde o início, use outro diretório.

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
- A reserva SQLite usa uma transação curta. O handler executa fora dela. Se o processo cair depois do efeito externo e antes do registro, a mesma chamada pode ocorrer novamente. O diário rejeita a gravação tardia depois que outra execução assume a reserva, mas apenas o serviço de destino consegue deduplicar o efeito externo.
- Ações e compensações têm prazo padrão de 30 segundos. `Saga::timeout` aceita de 1 ms a 1 h. Uma reserva vale pelo prazo em segundos inteiros mais seis segundos e é renovada em cada transição. Os handlers devem devolver o controle ao Tokio. Trabalho destacado ou uma requisição remota pode sobreviver ao timeout.

## Recuperar execuções

Registre a definição original no processo responsável pela retomada. Use `store.resume(&fluxo, tenant, id).await?` para retomar uma execução específica sem aguardar o intervalo de nova tentativa. A reserva de uma execução ativa continua valendo. Um fluxo em estado terminal retorna seus resultados sem repetir efeitos.

Para reprocessar um lote após reiniciar, execute `store.recover(&fluxo, tenant, 25).await?`. O método seleciona de 1 a 100 execuções por chamada. Inclui reservas expiradas em `Running` ou `Compensating` e ações em `Pending` com nova tentativa liberada. O intervalo entre tentativas cresce de 1 até 256 segundos. O retorno informa quantas execuções terminaram, foram compensadas, ficaram pendentes, falharam ou estavam ocupadas. A recuperação automática deixa `Failed` para intervenção explícita.

A aplicação escolhe quando varrer o diário e quais tenants atender. Uma tarefa [Cron](cron.md) pode repetir a varredura periodicamente. Preserve o código de cada versão até terminar as execuções pendentes.

## Armazenamento e limites

`SagaStore::open(caminho).await?` cria o arquivo e a tabela `arara_sagas_v1` se necessário. A configuração exige um arquivo local gravável. Em contêineres, use disco persistente e um único proprietário por diário. Bancos locais de pods diferentes não deduplicam chamadas entre si. Para operar com múltiplos pods, direcione sempre a mesma chave ao proprietário do respectivo diário e preserve o volume ao substituí-lo. A versão 0.8 não fornece um coordenador compartilhado entre nós.

O diário armazena entrada e resultados em texto JSON. Proteja o diretório, inclusive os backups. Use identificadores opacos em lugar de credenciais ou dados pessoais. Registros terminais continuam no banco para deduplicação. Planeje a retenção considerando possíveis reentregas e monitore o espaço disponível.

Cada fluxo aceita até 64 etapas com nomes únicos. Identificadores e nomes usam de 1 a 128 letras ASCII, dígitos, ponto, hífen ou sublinhado. A entrada e o resultado de cada etapa têm limite individual de 64 KiB e precisam caber no limite de aninhamento do JSON do diário. Uma saída inválida gera `Error::Payload` e preserva `Pending`. Corrija o adaptador para devolver uma referência compacta ao efeito já produzido antes de retomar.

Para executar os testes, use `cargo test --locked -p arara --no-default-features --features saga --test saga`.
