//! Benchmark sequencial do roteador real. Execute conforme docs/performance.md.
#[path = "../perf/routes.rs"]
mod routes;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, header::CONTENT_TYPE},
};
use serde_json::json;
use std::time::Instant;
use tower::ServiceExt;

struct Case {
    path: &'static str,
    input: Option<&'static str>,
    expected: &'static str,
}

impl Case {
    async fn sample(&self, router: &Router) -> u128 {
        let start = Instant::now();
        let request = match self.input {
            None => Request::get(self.path).body(Body::empty()),
            Some(input) => Request::post(self.path)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(input)),
        }
        .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        let (head, body) = response.into_parts();
        let body = to_bytes(body, 1024).await.unwrap();
        let elapsed = start.elapsed().as_nanos();
        assert_eq!(head.status, 200);
        assert_eq!(head.headers["x-request-id"].len(), 32);
        assert_eq!(body.as_ref(), self.expected.as_bytes());
        elapsed
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let count = std::env::var("ARARA_BENCH_SAMPLES")
        .unwrap_or_else(|_| "50000".into())
        .parse::<usize>()
        .expect("ARARA_BENCH_SAMPLES inteiro");
    assert!(
        (100..=1_000_000).contains(&count),
        "use 100 a 1000000 amostras"
    );
    let warmup = (count / 10).clamp(100, 2000);
    let router = routes::router();
    for case in [
        Case {
            path: "/ping",
            input: None,
            expected: "ok",
        },
        Case {
            path: "/produtos/42",
            input: None,
            expected: r#"{"id":42,"preco_centavos":250}"#,
        },
        Case {
            path: "/cotacao",
            input: Some(r#"{"quantidade":3}"#),
            expected: r#"{"total_centavos":750}"#,
        },
    ] {
        for _ in 0..warmup {
            case.sample(&router).await;
        }
        let mut latencies = Vec::with_capacity(count);
        let start = Instant::now();
        for _ in 0..count {
            latencies.push(case.sample(&router).await);
        }
        let seconds = start.elapsed().as_secs_f64();
        latencies.sort_unstable();
        let percentile = |p: usize| latencies[(count * p).div_ceil(100) - 1];
        println!(
            "{}",
            json!({
                "version": env!("CARGO_PKG_VERSION"),
                "method": if case.input.is_some() { "POST" } else { "GET" },
                "path": case.path,
                "warmup": warmup, "samples": count, "errors": 0,
                "rps": (count as f64 / seconds).round() as u64,
                "p50_ns": percentile(50), "p95_ns": percentile(95), "p99_ns": percentile(99)
            })
        );
    }
}
