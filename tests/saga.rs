#![cfg(feature = "saga")]

use arara::saga::{Error, Saga, SagaStore, Status, StepError};
use serde_json::{Value, json};
use std::{
    future::pending,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;

struct File(PathBuf);

impl File {
    fn new() -> Self {
        let name = format!("arara-sagas-{:032x}.sqlite", rand::random::<u128>());
        Self(std::env::temp_dir().join(name))
    }
    async fn open(&self) -> SagaStore {
        SagaStore::open(&self.0).await.unwrap()
    }
    fn expire(&self) {
        rusqlite::Connection::open(&self.0)
            .unwrap()
            .execute("UPDATE arara_sagas_v1 SET lease_until=0,retry_at=0", [])
            .unwrap();
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn noop() -> Saga {
    Saga::new("pedido-v1")
        .unwrap()
        .step(
            "verificar",
            |ctx| async move { Ok(ctx.input) },
            |_| async { Ok(()) },
        )
        .unwrap()
}

#[tokio::test]
async fn terminal_state_is_replayed_and_tenants_have_distinct_keys() {
    let file = File::new();
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let saga = Saga::new("pedido-v1")
        .unwrap()
        .step(
            "gravar",
            move |ctx| {
                calls.fetch_add(1, Ordering::Relaxed);
                async move { Ok(Value::String(ctx.idempotency_key)) }
            },
            |_| async { Ok(()) },
        )
        .unwrap();
    let first = file
        .open()
        .await
        .run(&saga, "acme", "42", json!({"qtd":2}))
        .await
        .unwrap();
    let db = file.open().await;
    let replay = db.run(&saga, "acme", "42", json!({"qtd":2})).await.unwrap();
    assert_eq!(first.status, Status::Completed);
    assert_eq!(replay.outputs, first.outputs);
    let other = db
        .run(&saga, "outro", "42", json!({"qtd":2}))
        .await
        .unwrap();
    assert_ne!(other.outputs, first.outputs);
    assert_eq!(count.load(Ordering::Relaxed), 2);
    assert!(matches!(
        db.run(&saga, "acme", "42", json!({"qtd":3})).await,
        Err(Error::Conflict)
    ));
    assert!(matches!(
        db.resume(&noop(), "acme", "42").await,
        Err(Error::Conflict)
    ));
    assert!(matches!(
        db.resume(&saga, "outro", "999").await,
        Err(Error::NotFound)
    ));
}

#[tokio::test]
async fn reversal_is_reverse_order_and_never_repeats_a_confirmed_undo() {
    let file = File::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut saga = Saga::new("pedido-v1").unwrap();
    for name in ["reservar", "cobrar", "enviar"] {
        let apply = log.clone();
        let undo = log.clone();
        saga = saga
            .step(
                name,
                move |ctx| {
                    apply
                        .lock()
                        .unwrap()
                        .push((ctx.step.clone(), ctx.idempotency_key));
                    async move {
                        if name == "enviar" {
                            Err(StepError::Reject)
                        } else {
                            Ok(json!(name))
                        }
                    }
                },
                move |ctx| {
                    assert_eq!(ctx.outputs[name], name);
                    undo.lock()
                        .unwrap()
                        .push((format!("desfazer-{name}"), ctx.idempotency_key));
                    async move {
                        if name == "reservar" && ctx.attempt == 1 {
                            Err(StepError::Retry)
                        } else {
                            Ok(())
                        }
                    }
                },
            )
            .unwrap();
    }
    let partial = file
        .open()
        .await
        .run(&saga, "acme", "1", Value::Null)
        .await
        .unwrap();
    assert_eq!(partial.status, Status::Failed);
    assert_eq!(partial.rejected_step.as_deref(), Some("enviar"));
    assert_eq!(partial.outputs.len(), 1);
    let db = file.open().await;
    assert_eq!(db.snapshot().await.unwrap().failed, 1);
    assert_eq!(db.recover(&saga, "acme", 1).await.unwrap().failed, 0);
    let reversed = db.resume(&saga, "acme", "1").await.unwrap();
    assert_eq!(reversed.status, Status::Compensated);
    assert!(reversed.outputs.is_empty());
    assert_eq!(
        db.resume(&saga, "acme", "1").await.unwrap().status,
        Status::Compensated
    );
    let trace = log.lock().unwrap();
    assert_eq!(
        trace.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(),
        [
            "reservar",
            "cobrar",
            "enviar",
            "desfazer-cobrar",
            "desfazer-reservar",
            "desfazer-reservar"
        ]
    );
    assert_ne!(trace[0].1, trace[4].1);
    assert_eq!(trace[4].1, trace[5].1);
}

#[tokio::test]
async fn recovery_retries_only_the_uncertain_action_under_the_same_key() {
    let file = File::new();
    let keys = Arc::new(Mutex::new(Vec::new()));
    let log = keys.clone();
    let saga = noop()
        .step(
            "confirmar",
            move |ctx| {
                log.lock().unwrap().push(ctx.idempotency_key);
                async move {
                    if ctx.attempt == 1 {
                        Err(StepError::Retry)
                    } else {
                        Ok(ctx.outputs["verificar"].clone())
                    }
                }
            },
            |_| async { Ok(()) },
        )
        .unwrap();
    let first = file
        .open()
        .await
        .run(&saga, "acme", "1", json!(42))
        .await
        .unwrap();
    assert_eq!(first.status, Status::Pending);
    let db = file.open().await;
    assert_eq!(
        db.run(&saga, "acme", "1", json!(42)).await.unwrap().status,
        Status::Pending
    );
    file.expire();
    assert_eq!(db.recover(&saga, "outro", 5).await.unwrap().completed, 0);
    assert_eq!(db.recover(&saga, "acme", 5).await.unwrap().completed, 1);
    assert_eq!(db.recover(&saga, "acme", 5).await.unwrap().completed, 0);
    assert_eq!(
        db.resume(&saga, "acme", "1").await.unwrap().outputs["confirmar"],
        42
    );
    let keys = keys.lock().unwrap();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], keys[1]);
}

#[tokio::test]
async fn separate_process_connections_exclude_competitors_and_fence_expired_owners() {
    let file = File::new();
    let first = file.open().await;
    let second = file.open().await;
    let begun = Arc::new(Notify::new());
    let gate = Arc::new(Notify::new());
    let started = begun.clone();
    let release = gate.clone();
    let saga = Saga::new("lote")
        .unwrap()
        .step(
            "postar",
            move |ctx| {
                let signal = started.clone();
                let wait = release.clone();
                async move {
                    if ctx.attempt == 1 {
                        signal.notify_one();
                        wait.notified().await;
                    }
                    Ok(json!(ctx.attempt))
                }
            },
            |_| async { Ok(()) },
        )
        .unwrap();
    let work = saga.clone();
    let old = tokio::spawn(async move { first.run(&work, "acme", "15", Value::Null).await });
    tokio::time::timeout(Duration::from_secs(5), begun.notified())
        .await
        .unwrap();
    assert!(matches!(
        second.resume(&saga, "acme", "15").await,
        Err(Error::Busy)
    ));
    assert_eq!(second.snapshot().await.unwrap().running, 1);
    file.expire();
    assert_eq!(second.recover(&saga, "acme", 1).await.unwrap().completed, 1);
    gate.notify_one();
    assert!(matches!(old.await.unwrap(), Err(Error::LeaseLost)));
    assert_eq!(
        second.resume(&saga, "acme", "15").await.unwrap().outputs["postar"],
        2
    );
}

#[tokio::test]
async fn cancellation_during_compensation_can_resume_after_restart() {
    let file = File::new();
    let db = file.open().await;
    let started = Arc::new(Notify::new());
    let called = started.clone();
    let saga = Saga::new("cadastro")
        .unwrap()
        .step(
            "validar",
            |_| async { Ok(Value::Null) },
            move |ctx| {
                let signal = called.clone();
                async move {
                    if ctx.attempt == 1 {
                        signal.notify_one();
                        pending::<()>().await;
                    }
                    Ok(())
                }
            },
        )
        .unwrap()
        .step(
            "registrar",
            |_| async { Err(StepError::Reject) },
            |_| async { Ok(()) },
        )
        .unwrap();
    let work = saga.clone();
    let task = tokio::spawn(async move { db.run(&work, "acme", "42", Value::Null).await });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    task.abort();
    assert!(task.await.is_err());
    let reopened = file.open().await;
    assert_eq!(reopened.snapshot().await.unwrap().compensating, 1);
    file.expire();
    assert_eq!(
        reopened
            .recover(&saga, "acme", 1)
            .await
            .unwrap()
            .compensated,
        1
    );
}

#[tokio::test]
async fn timeouts_and_panics_do_not_trigger_unsafe_reversal() {
    let file = File::new();
    let db = file.open().await;
    let reversed = Arc::new(AtomicBool::new(false));
    let canceled = reversed.clone();
    let saga = Saga::new("fluxo")
        .unwrap()
        .timeout(Duration::from_millis(10))
        .unwrap()
        .step(
            "reservar",
            |_| async { Ok(Value::Null) },
            move |_| {
                canceled.store(true, Ordering::Relaxed);
                async { Ok(()) }
            },
        )
        .unwrap()
        .step(
            "efetivar",
            |ctx| async move {
                if ctx.id == "panic" {
                    panic!("erro simulado")
                }
                pending().await
            },
            |_| async { Ok(()) },
        )
        .unwrap();
    for id in ["timeout", "panic"] {
        assert_eq!(
            db.run(&saga, "loja", id, Value::Null).await.unwrap().status,
            Status::Pending
        );
    }
    assert!(!reversed.load(Ordering::Relaxed));
}

#[tokio::test]
async fn snapshot_is_bounded_and_redacts_private_execution_fields() {
    let file = File::new();
    let db = file.open().await;
    for id in 0..23 {
        db.run(
            &noop(),
            "tenant_privado",
            &format!("secreto-{id}"),
            json!({"senha":"privada"}),
        )
        .await
        .unwrap();
    }
    let snapshot = db.snapshot().await.unwrap();
    assert_eq!(snapshot.completed, 23);
    assert_eq!(snapshot.recent.len(), 20);
    assert_eq!(snapshot.recent[0].steps_done, 1);
    let json = serde_json::to_string(&snapshot).unwrap();
    for secret in ["tenant_privado", "secreto", "senha", "privada", "verificar"] {
        assert!(!json.contains(secret));
    }
}

#[tokio::test]
async fn invalid_config_and_payload_are_rejected_before_the_first_step() {
    for path in ["", ":memory:", "file:unsafe"] {
        assert!(matches!(
            SagaStore::open(path).await,
            Err(Error::Configuration)
        ));
    }
    assert!(Saga::new("bad/name").is_err());
    assert!(
        noop()
            .step(
                "verificar",
                |_| async { Ok(Value::Null) },
                |_| async { Ok(()) }
            )
            .is_err()
    );
    assert!(noop().timeout(Duration::ZERO).is_err());
    let file = File::new();
    let db = file.open().await;
    assert!(matches!(
        db.run(&noop(), "tenant", "1", json!("a".repeat(65536)))
            .await,
        Err(Error::Payload)
    ));
    assert!(matches!(
        db.run(&noop(), "a:b", "1", Value::Null).await,
        Err(Error::Configuration)
    ));
    assert!(matches!(
        db.run(&Saga::new("v1").unwrap(), "acme", "1", Value::Null)
            .await,
        Err(Error::Configuration)
    ));
    assert_eq!(db.snapshot().await.unwrap().completed, 0);
}

#[tokio::test]
async fn invalid_output_is_recoverable_and_never_stored_in_the_journal() {
    let file = File::new();
    let db = file.open().await;
    let saga = Saga::new("v1")
        .unwrap()
        .step(
            "acao",
            |ctx| async move {
                if ctx.attempt == 1 {
                    Ok(json!("v".repeat(65536)))
                } else {
                    Ok(json!(17))
                }
            },
            |_| async { Ok(()) },
        )
        .unwrap();
    assert!(matches!(
        db.run(&saga, "loja", "1", Value::Null).await,
        Err(Error::Payload)
    ));
    assert_eq!(db.snapshot().await.unwrap().pending, 1);
    let retried = file.open().await.resume(&saga, "loja", "1").await.unwrap();
    assert_eq!(retried.status, Status::Completed);
    assert_eq!(retried.outputs["acao"], 17);
    let nested = (0..126).fold(Value::Null, |v, _| Value::Array(vec![v]));
    assert!(matches!(
        db.run(&saga, "loja", "2", nested).await,
        Err(Error::Payload)
    ));
}
