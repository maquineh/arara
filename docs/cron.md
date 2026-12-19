# Cron schedules in UTC

**English** · [Português (Brasil)](pt-BR/cron.md) · [All guides](README.md)

Enable the `cron` feature. Inside a Tokio runtime with timers enabled, each call to `add` starts an asynchronous task. The [report example](../examples/cron.rs) requests an immediate run, then follows a ten-second schedule until you press Ctrl+C.

```sh
cargo run --no-default-features --features cron --example cron
```

## Schedule a job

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

The job sends a signal over the Tokio channel so the consumer can generate the summary. If the consumer closes the channel, the handler returns `JobError`.

Schedules use **UTC** with one-second precision. The five fields are minute, hour, day of month, month, and day of week. For a six-field expression, put seconds first. Sunday accepts either 0 or 7. If an expression restricts both day of month and day of week, the job runs when either field matches.

| Expression | Run time |
| --- | --- |
| `30 8 * * 1-5` | 08:30 Monday through Friday |
| `0 0 1 * *` | Midnight on the first day of each month |
| `0,30 * * * * *` | At seconds 0 and 30 of every minute |
| `*/10 * * * * *` | Every ten seconds on the clock |

Each job has a unique name of 1–128 ASCII letters, digits, periods, hyphens, or underscores. Registering a duplicate name returns `Error::Duplicate`. The expression can contain up to 512 ASCII bytes. Registration fails if the expression is invalid or has no future occurrence.

## APIs created with `arara new`

The `serve` command invokes the callbacks registered with `Application::schedule` at startup and stops the scheduler at shutdown. The generated project includes an optional `verificar-banco` job that starts a transaction and rolls it back. To check connectivity every five minutes, set `ARARA_DB_CHECK_CRON='*/5 * * * *'` before starting the API. Leaving this variable unset disables the job.

Register additional jobs with `app.schedule(|cron| { ... })` before calling `run`. You can also access the shared scheduler through `Inject<Scheduler>`. When Arara Admin is active, users with the `arara:admin:read` client role can inspect jobs. The `arara:admin:write` role lets them pause and resume jobs.

To coordinate scheduled runs across API replicas, set `ARARA_CRON_REDIS_URL` and `ARARA_CRON_PREFIX`. The prefix defaults to the application title. Redis cache settings are independent of these settings.

## Control jobs within a process

Keep a scheduler instance alive for the lifetime of the application. Share clones with services and Arara Admin. Each job runs one handler at a time. Different jobs can run in parallel. When a handler finishes, the scheduler calculates the next future occurrence and skips any occurrences that fell during the run.

| Call | Effect |
| --- | --- |
| `cron.run_now("resumo")?` | Reserves a manual run in the local process. Returns `Busy` if the job is already running and `Paused` if suspended |
| `cron.pause("resumo")?` | Suspends future runs and lets accepted work finish |
| `cron.resume("resumo")?` | Resumes the schedule from the current time |
| `cron.snapshot()` | Lists jobs by name. The `next_run` field contains a UTC timestamp in RFC 3339 format and is empty while the job is running or paused |
| `cron.remove("resumo")?` | Removes an idle job. Returns `Busy` if the job is running |
| `cron.shutdown().await` | Stops the scheduler for all clones, cancels active handlers, and waits for the Tokio tasks to finish |

Counters are local to each process. `runs` counts completed attempts. `failures` includes `Err(JobError)` results, recoverable panics, and Redis reservation failures. The next run follows the regular schedule. The library discards the underlying business error. The process's panic hook may still write logs.

Avoid blocking operations inside a handler. Cancellation takes effect when the task yields control to Tokio. To finish all work in progress, pause the jobs and wait for `running == false` before calling `shutdown`. Set a deadline for this wait in the application. Shutdown leaves external writes intact. Detached tasks started by handlers can keep running.

## Coordinate replicas with Redis

With the `cron,redis` features, replace `Scheduler::new()` with `Scheduler::with_redis(&url, "loja-producao")?`. Load the URL from your secret manager and use the same Redis instance, namespace, and schedule on all replicas. The namespace accepts the same characters as job names and has a 64-byte limit. Synchronize the clocks on all replicas.

For each scheduled occurrence, replicas compete for a key made up of the namespace, job name, and scheduled UTC second. The `SET NX EX 300` operation allows only the winner to run the handler while the reservation exists. Other replicas skip that occurrence without incrementing their counters. If reserving the key fails or takes longer than 500 ms, the scheduler records a failure and skips the handler. Manual runs bypass coordination. Control commands affect only the process that receives them.

**Each reservation covers a single scheduled time.** Different replicas may run successive occurrences in parallel. Losing a key or letting a reservation expire can allow duplicates. If the winner stops after reserving the key, that occurrence can be lost. The scheduler stores jobs in memory, so register them on every startup. For durable work, the handler can publish a message to [RabbitMQ jobs](jobs.md). Use an idempotency key when writing the result.

## Tests

The second command uses a disposable Redis instance specified by `ARARA_REDIS_TEST_URL` and creates temporary keys in a random namespace.

```sh
cargo test --locked -p arara --no-default-features --features cron --lib cron::
cargo test --locked -p arara --no-default-features --features cron,redis --lib redis_live_cron -- --ignored
```
