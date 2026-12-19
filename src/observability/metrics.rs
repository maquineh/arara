use std::{
    collections::BTreeMap,
    fmt::Write,
    time::{Duration, Instant},
};

use serde::Serialize;

const LEVELS: [f64; 17] = [
    0.00005, 0.0001, 0.00025, 0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0,
    2.5, 5.0, 10.0,
];
const LIMIT: usize = 255;

#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub requests: u64,
    pub errors: u64,
    pub in_flight: u64,
    pub avg_ms: f64,
    pub routes: Vec<RouteStats>,
    /// Até 60 segundos, do mais antigo ao atual (parcial).
    pub history: Vec<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RouteStats {
    pub method: String,
    pub route: String,
    pub requests: u64,
    pub errors: u64,
    pub avg_ms: f64,
}

#[derive(Clone, Default)]
struct Series {
    count: u64,
    errors: u64,
    seconds: f64,
    buckets: [u64; LEVELS.len()],
}

impl Series {
    fn avg_ms(&self) -> f64 {
        self.seconds * 1000.0 / self.count.max(1) as f64
    }
}

#[derive(Clone)]
pub(super) struct Metrics {
    routes: BTreeMap<(String, String), Series>,
    epoch: Instant,
    slots: [(u64, u64); 60],
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            routes: BTreeMap::new(),
            epoch: Instant::now(),
            slots: [(0, 0); 60],
        }
    }
}

impl Metrics {
    pub(super) fn record(&mut self, method: &str, route: String, error: bool, elapsed: Duration) {
        self.tick(self.epoch.elapsed().as_secs());
        let mut key = (method.to_owned(), route);
        if self.routes.len() >= LIMIT && !self.routes.contains_key(&key) {
            key = ("OTHER".to_owned(), "<overflow>".to_owned());
        }
        let series = self.routes.entry(key).or_default();
        series.count += 1;
        series.errors += u64::from(error);
        let seconds = elapsed.as_secs_f64();
        series.seconds += seconds;
        for (count, bound) in series.buckets.iter_mut().zip(LEVELS) {
            *count += u64::from(seconds <= bound);
        }
    }

    fn tick(&mut self, now: u64) {
        let slot = &mut self.slots[(now % 60) as usize];
        if slot.0 != now {
            *slot = (now, 0);
        }
        slot.1 += 1;
    }

    fn history(&self, now: u64) -> Vec<u64> {
        (now.saturating_sub(59)..=now)
            .map(|second| {
                let (stamp, count) = self.slots[(second % 60) as usize];
                if stamp == second { count } else { 0 }
            })
            .collect()
    }

    pub(super) fn snapshot(&self, in_flight: u64) -> Snapshot {
        let mut total = Series::default();
        let routes = self
            .routes
            .iter()
            .map(|((method, route), series)| {
                total.count += series.count;
                total.errors += series.errors;
                total.seconds += series.seconds;
                RouteStats {
                    method: method.clone(),
                    route: route.clone(),
                    requests: series.count,
                    errors: series.errors,
                    avg_ms: series.avg_ms(),
                }
            })
            .collect();
        Snapshot {
            requests: total.count,
            errors: total.errors,
            in_flight,
            avg_ms: total.avg_ms(),
            routes,
            history: self.history(self.epoch.elapsed().as_secs()),
        }
    }

    pub(super) fn render(&self, service: &str, in_flight: u64) -> String {
        // Cada família fica contígua no formato de texto 0.0.4 do Prometheus.
        let mut text = format!(
            "# HELP arara_http_in_flight Requests waiting for a response.\n\
             # TYPE arara_http_in_flight gauge\n\
             arara_http_in_flight{{service=\"{service}\"}} {in_flight}\n"
        );
        for (name, help, kind) in [
            (
                "arara_http_requests_total",
                "Completed HTTP requests.",
                "counter",
            ),
            (
                "arara_http_errors_total",
                "HTTP responses with status 5xx.",
                "counter",
            ),
            (
                "arara_http_request_duration_seconds",
                "Time to response headers.",
                "histogram",
            ),
        ] {
            writeln!(text, "# HELP {name} {help}\n# TYPE {name} {kind}").unwrap();
            for ((method, route), s) in &self.routes {
                let route = route
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('\n', "\\n");
                let labels = format!("service=\"{service}\",method=\"{method}\",route=\"{route}\"");
                match name {
                    "arara_http_requests_total" => {
                        writeln!(text, "{name}{{{labels}}} {}", s.count).unwrap()
                    }
                    "arara_http_errors_total" => {
                        writeln!(text, "{name}{{{labels}}} {}", s.errors).unwrap()
                    }
                    _ => {
                        for (level, count) in LEVELS.iter().zip(s.buckets) {
                            writeln!(text, "{name}_bucket{{{labels},le=\"{level}\"}} {count}")
                                .unwrap();
                        }
                        writeln!(text, "{name}_bucket{{{labels},le=\"+Inf\"}} {}", s.count)
                            .unwrap();
                        writeln!(text, "{name}_sum{{{labels}}} {}", s.seconds).unwrap();
                        writeln!(text, "{name}_count{{{labels}}} {}", s.count).unwrap();
                    }
                }
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_rolls_over_and_never_pads_before_creation() {
        let mut metrics = Metrics::default();
        metrics.tick(0);
        metrics.tick(0);
        metrics.tick(2);
        assert_eq!(metrics.history(2), vec![2, 0, 1]);
        metrics.tick(60);
        let history = metrics.history(61);
        assert_eq!(history.len(), 60);
        assert_eq!((history[0], history[58], history[59]), (1, 1, 0));
        assert_eq!(metrics.history(121), vec![0; 60]);
    }

    #[test]
    fn bounded_routes_preserve_totals_and_cumulative_buckets() {
        let mut metrics = Metrics::default();
        for i in 0..300 {
            metrics.record(
                "GET",
                format!("/r/{i}"),
                i % 2 == 0,
                Duration::from_millis(250),
            );
        }
        let snapshot = metrics.snapshot(0);
        assert_eq!(snapshot.routes.len(), 256);
        assert_eq!(snapshot.requests, 300);
        assert_eq!(snapshot.errors, 150);
        assert_eq!(snapshot.avg_ms, 250.0);
        let body = metrics.render("arara", 0);
        assert!(body.contains("route=\"<overflow>\",le=\"0.1\"} 0\n"));
        assert!(body.contains("route=\"<overflow>\",le=\"0.25\"} 45\n"));
        assert!(body.contains("route=\"<overflow>\",le=\"+Inf\"} 45\n"));
    }
}
