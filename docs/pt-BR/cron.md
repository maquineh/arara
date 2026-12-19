# Cron em UTC

[English](../cron.md) · **Português (Brasil)** · [Todos os guias](README.md)

Ative a feature `cron`. Dentro de um runtime Tokio com temporizadores, cada chamada a `add` inicia uma tarefa assíncrona. O [exemplo de relatório](../../examples/cron.rs) solicita uma execução imediata, segue a agenda a cada dez segundos e encerra com Ctrl+C.

```sh
cargo run --no-default-features --features cron --example cron
```

## Agendar uma tarefa

```rust
use arara::cron::{Error, JobError, Scheduler};

fn agendar(fila: tokio::sync::mpsc::Sender<()>) -> Result<Scheduler, Error> {
    let cron = Scheduler::new();
    cron.add("resumo", "30 8 * * 1-5", move || {
        let fila = fila.clone();
        async move { fila.send(()).await.map_err(|_| JobError) }
    })?;
    Ok(cron)
}
```

A tarefa envia um sinal pelo canal Tokio para que o consumidor gere o resumo. Se o consumidor fechar o canal, o handler retorna `JobError`.

O horário é **UTC** e tem precisão de um segundo. Use cinco campos na ordem minuto, hora, dia do mês, mês e dia da semana. Se incluir o sexto campo, coloque os segundos no início. O domingo aceita 0 ou 7. Uma expressão com dia do mês e dia da semana restritos dispara quando qualquer um dos dois coincide.

| Expressão | Quando executa |
| --- | --- |
| `30 8 * * 1-5` | Às 08h30 de segunda a sexta |
| `0 0 1 * *` | À meia-noite do primeiro dia de cada mês |
| `0,30 * * * * *` | No segundo 0 e no segundo 30 de cada minuto |
| `*/10 * * * * *` | A cada dez segundos, alinhado ao relógio |

O nome identifica a tarefa e aceita de 1 a 128 caracteres ASCII entre letras, números, ponto, hífen e sublinhado. Um nome repetido retorna `Error::Duplicate`. A expressão aceita até 512 bytes ASCII. O registro falha se a expressão for inválida ou se não houver ocorrência futura.

## APIs criadas com `arara new`

O comando `serve` chama os registros de `Application::schedule` na inicialização e encerra a agenda ao desligar. O projeto gerado inclui a tarefa opcional `verificar-banco`, que abre uma transação e faz rollback. Para verificar a conexão a cada cinco minutos, defina `ARARA_DB_CHECK_CRON='*/5 * * * *'` antes de iniciar a API. Sem essa variável a tarefa fica desabilitada.

Registre outras tarefas com `app.schedule(|cron| { ... })` antes de `run`. A instância compartilhada também está disponível por `Inject<Scheduler>`. Quando o Arara Admin estiver ativo, usuários com o papel de cliente `arara:admin:read` podem consultar as tarefas e o papel `arara:admin:write` permite pausá-las e retomá-las.

Para coordenar o disparo automático entre réplicas da API, defina `ARARA_CRON_REDIS_URL` e `ARARA_CRON_PREFIX`. O prefixo padrão é o título da aplicação. A configuração de Redis do cache é independente.

## Controle pelo processo

Guarde uma instância durante a vida da aplicação. Compartilhe clones com os serviços e com o Arara Admin. Cada tarefa executa um handler por vez. Tarefas diferentes podem executar em paralelo. Ao terminar o handler, o agendador calcula o próximo horário futuro e descarta os horários que passaram durante a execução.

| Chamada | Efeito |
| --- | --- |
| `cron.run_now("resumo")?` | Reserva uma execução manual local. Retorna `Busy` se já estiver ocupada e `Paused` se estiver suspensa |
| `cron.pause("resumo")?` | Suspende os próximos disparos e permite terminar o que já foi aceito |
| `cron.resume("resumo")?` | Retoma a agenda a partir de agora |
| `cron.snapshot()` | Lista tarefas em ordem de nome. O campo `next_run` traz o instante UTC em RFC 3339 e fica vazio durante a execução ou pausa |
| `cron.remove("resumo")?` | Remove a tarefa ociosa. Retorna `Busy` se estiver em execução |
| `cron.shutdown().await` | Fecha a agenda de todos os clones, cancela os handlers ativos e aguarda o fim das tarefas Tokio |

Os contadores são locais ao processo. `runs` conta tentativas concluídas e `failures` inclui retornos `Err(JobError)`, pânicos recuperáveis e falhas ao reservar em Redis. O próximo disparo usa a agenda normal. A biblioteca não guarda o erro de negócio. O hook de pânico configurado pelo processo ainda pode produzir logs.

Evite operações bloqueantes dentro do handler. O cancelamento acontece quando a tarefa devolve o controle ao Tokio. Para concluir todo o trabalho em curso, pause as tarefas e aguarde `running == false` antes de chamar `shutdown`. Implemente um prazo para essa espera na aplicação. O fechamento não desfaz gravações externas e não cancela tarefas destacadas pelo handler.

## Coordenar réplicas com Redis

Com as features `cron,redis`, substitua `Scheduler::new()` por `Scheduler::with_redis(&url, "loja-producao")?`. Carregue a URL do gerenciador de segredos e use o mesmo Redis, namespace e agenda em todas as réplicas. O namespace aceita os caracteres do nome da tarefa e tem limite de 64 bytes. Sincronize os relógios das réplicas.

Cada ocorrência automática disputa uma chave formada pelo namespace, nome e segundo UTC programado. A operação `SET NX EX 300` permite que só o vencedor execute o handler enquanto existir a reserva. As outras réplicas pulam a ocorrência sem incrementar os contadores. Se a reserva falhar ou ultrapassar 500 ms, o agendador registra uma falha e pula o handler. A execução manual ignora a disputa, e os comandos de controle afetam somente o processo que os recebeu.

**A reserva cobre um horário específico.** Réplicas diferentes podem executar horários sucessivos em paralelo. A perda de uma chave ou a expiração da reserva pode permitir repetições. Se o vencedor parar após reservar, aquela ocorrência pode se perder. A agenda é mantida em memória e deve ser registrada a cada inicialização. Para trabalho durável, o handler pode publicar uma mensagem nos [jobs com RabbitMQ](jobs.md). Use uma chave idempotente ao gravar o resultado do trabalho.

## Testar

O segundo comando usa um Redis descartável indicado por `ARARA_REDIS_TEST_URL` e cria chaves temporárias com namespace aleatório.

```sh
cargo test --locked -p arara --no-default-features --features cron --lib cron::
cargo test --locked -p arara --no-default-features --features cron,redis --lib redis_live_cron -- --ignored
```
