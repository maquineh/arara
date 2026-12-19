use arara::resilience::{Config, Failure, Policy};
use std::future::{pending, ready};
use tokio::sync::oneshot;

fn base() -> Config {
    Config {
        max_concurrent: 1,
        attempts: 3,
        backoff_ms: 1,
        ..Default::default()
    }
}

#[test]
fn bad_budgets_are_rejected() {
    for config in [
        Config {
            attempts: 0,
            ..base()
        },
        Config {
            max_concurrent: 0,
            ..base()
        },
        Config {
            timeout_ms: 0,
            ..base()
        },
        Config {
            total_ms: 50,
            ..base()
        },
        Config {
            attempts: 9,
            ..base()
        },
        Config {
            backoff_ms: 0,
            ..base()
        },
    ] {
        assert!(Policy::new(config).is_err());
    }
}

#[tokio::test]
async fn bulkhead_is_shared_by_clones_and_released_on_cancellation() {
    let policy = Policy::new(base()).unwrap();
    let copy = policy.clone();
    let (tx, rx) = oneshot::channel();
    let task = tokio::spawn(async move {
        copy.once(|| async {
            tx.send(()).unwrap();
            pending::<Result<(), ()>>().await
        })
        .await
    });
    rx.await.unwrap();
    assert_eq!(policy.available(), 0);
    assert_eq!(
        policy.retry(|| ready(Ok::<_, ()>(1)), |_| true).await,
        Err(Failure::Busy)
    );
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(policy.available(), 1);
    assert_eq!(policy.once(|| ready(Ok::<_, ()>(1))).await, Ok(1));
}

#[tokio::test]
async fn only_transient_errors_are_retried() {
    let policy = Policy::new(base()).unwrap();
    for (errors, calls, expected) in [
        (vec![503, 502, 200], 3, Ok(200)),
        (vec![503, 400, 200], 2, Err(Failure::Failed(400))),
        (vec![502; 4], 3, Err(Failure::Failed(502))),
    ] {
        let mut n = 0;
        let result = policy
            .retry(
                || {
                    let v = errors[n];
                    n += 1;
                    ready(if v == 200 { Ok(v) } else { Err(v) })
                },
                |v| *v >= 500,
            )
            .await;
        assert_eq!(result, expected);
        assert_eq!(n, calls);
    }
}

#[tokio::test]
async fn total_timeout_stops_backoff_and_returns_the_slot() {
    let policy = Policy::new(Config {
        timeout_ms: 10,
        total_ms: 20,
        backoff_ms: 100,
        ..base()
    })
    .unwrap();
    let mut calls = 0;
    let result = policy
        .retry(
            || {
                calls += 1;
                pending::<Result<(), ()>>()
            },
            |_| true,
        )
        .await;
    assert_eq!(calls, 1);
    assert_eq!(result, Err(Failure::Timeout));
    assert_eq!(
        policy.once(pending::<Result<(), ()>>).await,
        Err(Failure::Timeout)
    );
    assert_eq!(policy.available(), 1);
}
