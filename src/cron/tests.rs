use super::*;
use std::{
    future::pending,
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::time::timeout;

const YEARLY: &str = "0 0 1 1 *";

async fn idle(scheduler: &Scheduler) -> JobStatus {
    timeout(Duration::from_secs(3), async {
        loop {
            let job = scheduler.snapshot().pop().unwrap();
            if !job.running && job.runs > 0 {
                return job;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap()
}

#[test]
fn utc_schedule_starts_on_whole_seconds() {
    let start = "2024-02-28T23:59:58.740Z".parse::<DateTime<Utc>>().unwrap();
    for (expression, expected) in [
        ("0 0 29 2 *", "2024-02-29T00:00:00Z"),
        ("*/5 * * * * *", "2024-02-29T00:00:00Z"),
        ("* * * * * *", "2024-02-28T23:59:59Z"),
        ("30 8 * * 1-5", "2024-02-29T08:30:00Z"),
        ("0 0 * * 7", "2024-03-03T00:00:00Z"),
    ] {
        assert_eq!(
            next(&parse(expression).unwrap(), start).unwrap(),
            expected.parse::<DateTime<Utc>>().unwrap()
        );
    }
}

#[test]
fn rejects_bad_input_and_missing_runtime() {
    let scheduler = Scheduler::new();
    let handler = || async { Ok(()) };
    for bad in [
        "",
        "x y z a b",
        "60 * * * *",
        "0 0 31 2 *",
        "*/0 * * * *",
        "1,,2 * * * *",
        "* * * * * * *",
    ] {
        assert_eq!(
            scheduler.add("ok", bad, handler),
            Err(Error::InvalidSchedule)
        );
    }
    assert_eq!(
        scheduler.add("a:b", YEARLY, handler),
        Err(Error::InvalidName)
    );
    assert_eq!(scheduler.add("ok", YEARLY, handler), Err(Error::NoRuntime));
}

#[tokio::test]
async fn pause_resume_and_manual_reservation_are_shared() {
    let scheduler = Scheduler::new();
    let other = scheduler.clone();
    let release = Arc::new(Notify::new());
    let wait = release.clone();
    scheduler
        .add("relatorio", YEARLY, move || {
            let wait = wait.clone();
            async move {
                wait.notified().await;
                Ok(())
            }
        })
        .unwrap();
    assert_eq!(
        other.add("relatorio", YEARLY, || async { Ok(()) }),
        Err(Error::Duplicate)
    );
    other.pause("relatorio").unwrap();
    assert_eq!(scheduler.run_now("relatorio"), Err(Error::Paused));
    assert!(scheduler.snapshot()[0].next_run.is_none());
    scheduler.resume("relatorio").unwrap();
    assert!(other.snapshot()[0].next_run.is_some());
    scheduler.run_now("relatorio").unwrap();
    assert_eq!(other.run_now("relatorio"), Err(Error::Busy));
    assert_eq!(other.remove("relatorio"), Err(Error::Busy));
    other.pause("relatorio").unwrap();
    release.notify_one();
    let status = idle(&scheduler).await;
    assert_eq!((status.runs, status.failures), (1, 0));
    assert!(status.paused && status.next_run.is_none());
    scheduler.remove("relatorio").unwrap();
    assert_eq!(other.resume("relatorio"), Err(Error::NotFound));
    assert!(other.snapshot().is_empty());
}

#[tokio::test]
async fn failure_and_panic_are_counted_and_do_not_stop_future_runs() {
    let scheduler = Scheduler::new();
    let calls = AtomicUsize::new(0);
    scheduler
        .add("falha", YEARLY, move || {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            async move {
                match n {
                    0 => Err(JobError),
                    1 => panic!("pânico de teste"),
                    _ => Ok(()),
                }
            }
        })
        .unwrap();
    for (runs, failures) in [(1, 1), (2, 2), (3, 2)] {
        scheduler.run_now("falha").unwrap();
        let status = idle(&scheduler).await;
        assert_eq!((status.runs, status.failures), (runs, failures));
    }
}

#[tokio::test]
async fn timer_fires_and_shutdown_cancels_the_active_future() {
    let scheduler = Scheduler::new();
    let started = Arc::new(Notify::new());
    let signal = started.clone();
    let resource = Arc::new(());
    let held = resource.clone();
    scheduler
        .add("timer", "* * * * * *", move || {
            let signal = signal.clone();
            let held = held.clone();
            async move {
                signal.notify_one();
                pending::<()>().await;
                drop(held);
                Ok(())
            }
        })
        .unwrap();
    timeout(Duration::from_secs(3), started.notified())
        .await
        .unwrap();
    assert_eq!(scheduler.run_now("timer"), Err(Error::Busy));
    let other = scheduler.clone();
    tokio::join!(scheduler.shutdown(), other.shutdown());
    assert_eq!(Arc::strong_count(&resource), 1);
    assert_eq!(scheduler.pause("timer"), Err(Error::Closed));
    assert_eq!(
        other.add("timer", YEARLY, || async { Ok(()) }),
        Err(Error::Closed)
    );
}

#[cfg(feature = "redis")]
#[tokio::test]
#[ignore = "requer ARARA_REDIS_TEST_URL"]
async fn redis_live_cron_deduplicates_each_utc_second_per_job() {
    let url = std::env::var("ARARA_REDIS_TEST_URL").unwrap();
    let ns = format!("cron-test-{}", rand::random::<u64>());
    let first = Scheduler::with_redis(&url, &ns)
        .unwrap()
        .coordinator
        .unwrap();
    let second = Scheduler::with_redis(&url, &ns)
        .unwrap()
        .coordinator
        .unwrap();
    let due = Utc::now();
    let (one, two) = tokio::join!(first.claim("a", due), second.claim("a", due));
    assert_ne!(one.unwrap(), two.unwrap());
    assert!(!second.claim("a", due).await.unwrap());
    assert!(first.claim("b", due).await.unwrap());
    assert!(
        second
            .claim("a", due + chrono::Duration::seconds(1))
            .await
            .unwrap()
    );
}

#[cfg(feature = "redis")]
#[tokio::test]
async fn unavailable_coordinator_skips_business_handler() {
    // O socket aceita a conexão mas não responde ao protocolo Redis.
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("redis://{}", socket.local_addr().unwrap());
    let scheduler = Scheduler::with_redis(&url, "loja").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    scheduler
        .add("timer", "* * * * * *", move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async { Ok(()) }
        })
        .unwrap();
    let status = idle(&scheduler).await;
    assert_eq!(status.failures, status.runs);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    scheduler.shutdown().await;
}

#[cfg(feature = "redis")]
#[tokio::test]
#[ignore = "requer ARARA_REDIS_TEST_URL"]
async fn redis_live_cron_only_one_replica_starts_the_handler() {
    let url = std::env::var("ARARA_REDIS_TEST_URL").unwrap();
    let ns = format!("cron-test-{}", rand::random::<u64>());
    let first = Scheduler::with_redis(&url, &ns).unwrap();
    let second = Scheduler::with_redis(&url, &ns).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let due = Utc::now();
    for replica in [&first, &second] {
        let count = calls.clone();
        replica
            .add("job", YEARLY, move || {
                count.fetch_add(1, Ordering::SeqCst);
                async { Ok(()) }
            })
            .unwrap();
        // Dispare a mesma ocorrência nas duas réplicas sem esperar a virada do ano.
        replica
            .update("job", |_, state| {
                state.next = Some(due);
                Ok(())
            })
            .unwrap();
    }
    for replica in [&first, &second] {
        timeout(Duration::from_secs(3), async {
            loop {
                let rescheduled = replica.registry.lock().unwrap().jobs["job"]
                    .job
                    .state
                    .lock()
                    .unwrap()
                    .next
                    .is_some_and(|next| next > due);
                if rescheduled {
                    break;
                }
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(replica.snapshot()[0].failures, 0);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(first.snapshot()[0].runs + second.snapshot()[0].runs, 1);
    tokio::join!(first.shutdown(), second.shutdown());
}
