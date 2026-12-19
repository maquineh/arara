//! Métricas OpenTelemetry e eventos de tracing para operações do ORM.
//! Configure o provedor global de métricas antes da primeira consulta.
//! Os atributos vêm de listas fechadas, sem SQL bruto ou parâmetros.

use crate::{Dialect, Error, Outcome, Result, db::DbError};
use opentelemetry::{
    KeyValue, global,
    metrics::{Counter, Histogram, Meter},
};
use std::{future::Future, sync::LazyLock, time::Instant};
use tracing::Instrument;

/// Nome do escopo de instrumentação OpenTelemetry.
pub const SCOPE: &str = "arara-orm";
/// Histograma da duração da operação no cliente, em segundos.
pub const DURATION: &str = "db.client.operation.duration";
/// Contador de falhas e operações interrompidas.
pub const ERRORS: &str = "arara.orm.operation.errors";
/// Contador de linhas retornadas ou afetadas pelos comandos concluídos.
pub const ROWS: &str = "arara.orm.operation.rows";

// A saída só pode ser uma das constantes. Uma instrução com comentário
// inicial ou verbo desconhecido nunca vira um identificador dinâmico.
pub(crate) fn operation(sql: &str) -> &'static str {
    let first = sql.split_ascii_whitespace().next().unwrap_or_default();
    [
        "SELECT",
        "INSERT",
        "UPDATE",
        "DELETE",
        "MERGE",
        "WITH",
        "CREATE",
        "ALTER",
        "DROP",
        "LOCK",
        "SAVEPOINT",
        "ROLLBACK",
        "RELEASE",
        "BEGIN",
        "CALL",
        "TRUNCATE",
    ]
    .into_iter()
    .find(|op| op.eq_ignore_ascii_case(first))
    .unwrap_or("OTHER")
}

fn error_type(error: &Error) -> &'static str {
    match error {
        Error::Db(DbError::PoolTimeout) => "pool_timeout",
        Error::Db(DbError::PoolUnavailable) => "pool_unavailable",
        Error::Db(DbError::Config(_)) => "configuration",
        Error::Db(DbError::Worker) => "worker",
        Error::Db(DbError::Cardinality) | Error::Decode => "decode",
        Error::Db(DbError::Aborted) | Error::RollbackOnly => "aborted",
        Error::Db(DbError::Rollback { .. }) | Error::Rollback { .. } => "rollback",
        Error::Db(_) => "database",
        Error::Migration(_) => "migration",
        Error::NotFound => "not_found",
        Error::Invalid(_) | Error::Relation(_) | Error::MissingFilter => "validation",
    }
}

struct Metrics {
    duration: Histogram<f64>,
    errors: Counter<u64>,
    rows: Counter<u64>,
}

static METRICS: LazyLock<Metrics> = LazyLock::new(|| Metrics::new(&global::meter(SCOPE)));

impl Metrics {
    fn new(meter: &Meter) -> Self {
        let duration = meter
            .f64_histogram(DURATION)
            .with_unit("s")
            .with_boundaries(vec![0.001, 0.005, 0.01, 0.05, 0.1, 0.5, 1., 5., 10., 30.])
            .build();
        Self {
            duration,
            errors: meter.u64_counter(ERRORS).with_unit("{error}").build(),
            rows: meter.u64_counter(ROWS).with_unit("{row}").build(),
        }
    }
}

struct Timer<'a> {
    metrics: &'a Metrics,
    system: &'static str,
    operation: &'static str,
    start: Instant,
    finished: bool,
}

impl Timer<'_> {
    fn finish(&mut self, result: std::result::Result<u64, &'static str>) {
        self.finished = true;
        let elapsed = self.start.elapsed().as_secs_f64();
        let system = KeyValue::new("db.system.name", self.system);
        let operation = KeyValue::new("db.operation.name", self.operation);
        match result {
            Ok(affected) => {
                let attrs = [system, operation];
                self.metrics.duration.record(elapsed, &attrs);
                self.metrics.rows.add(affected, &attrs);
                tracing::debug!(
                    target: "arara_orm::sql",
                    {
                        db.system.name = self.system,
                        db.operation.name = self.operation,
                        duration_ms = elapsed * 1000.0,
                        failed = false,
                        affected,
                    },
                    "operação SQL concluída"
                );
            }
            Err(reason) => {
                let attrs = [system, operation, KeyValue::new("error.type", reason)];
                self.metrics.duration.record(elapsed, &attrs);
                self.metrics.errors.add(1, &attrs);
                tracing::warn!(
                    target: "arara_orm::sql",
                    {
                        db.system.name = self.system,
                        db.operation.name = self.operation,
                        duration_ms = elapsed * 1000.0,
                        failed = true,
                        error.type = reason,
                    },
                    "operação SQL interrompida"
                );
            }
        }
    }
}

impl Drop for Timer<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.finish(Err("cancelled"));
        }
    }
}

pub(crate) async fn observe(
    dialect: Dialect,
    sql: &str,
    run: impl Future<Output = Result<Outcome>>,
) -> Result<Outcome> {
    let system = match dialect {
        Dialect::Postgres => "postgresql",
        Dialect::Oracle => "oracle.db",
    };
    let op = operation(sql);
    let span = tracing::debug_span!(
        target: "arara_orm::sql",
        "db.client.operation",
        "db.system.name" = system,
        "db.operation.name" = op
    );
    async move {
        let mut timer = Timer {
            metrics: &METRICS,
            system,
            operation: op,
            start: Instant::now(),
            finished: false,
        };
        let result = run.await;
        timer.finish(result.as_ref().map(|out| out.affected).map_err(error_type));
        result
    }
    .instrument(span)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentelemetry::metrics::{
        HistogramBuilder, InstrumentBuilder, InstrumentProvider, SyncInstrument,
    };
    use std::sync::{Arc, Mutex};
    use tracing::{
        Event, Metadata, Subscriber,
        field::{Field, Visit},
        span::{Attributes, Id, Record},
    };

    #[test]
    fn sql_is_reduced_to_a_fixed_label() {
        assert_eq!(operation("\n sElEct 'um segredo'"), "SELECT");
        assert_eq!(operation("insert all into credenciais"), "INSERT");
        for sql in [
            "",
            "  ",
            "SELECT_PASSWORD",
            "/* senha */ DELETE",
            "🎯",
            "42",
        ] {
            assert_eq!(operation(sql), "OTHER");
        }
    }

    // Um provedor privado ao teste observa os próprios instrumentos da
    // API OpenTelemetry sem mudar o provedor global de outros testes.
    type Sample = (String, String, Vec<KeyValue>);
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<Sample>>>);
    struct Sink(String, Capture);
    impl<T: ToString> SyncInstrument<T> for Sink {
        fn measure(&self, value: T, attributes: &[KeyValue]) {
            self.1
                .0
                .lock()
                .unwrap()
                .push((self.0.clone(), value.to_string(), attributes.to_vec()));
        }
    }

    impl InstrumentProvider for Capture {
        fn u64_counter(&self, builder: InstrumentBuilder<'_, Counter<u64>>) -> Counter<u64> {
            Counter::new(Arc::new(Sink(builder.name.into(), self.clone())))
        }
        fn f64_histogram(&self, builder: HistogramBuilder<'_, Histogram<f64>>) -> Histogram<f64> {
            assert_eq!(builder.unit.as_deref(), Some("s"));
            Histogram::new(Arc::new(Sink(builder.name.into(), self.clone())))
        }
    }

    #[test]
    fn metrics_cover_success_failure_and_cancel_exactly_once() {
        let capture = Capture::default();
        let metrics = Metrics::new(&Meter::new(Arc::new(capture.clone())));
        let start = || Timer {
            metrics: &metrics,
            system: "oracle.db",
            operation: "UPDATE",
            start: Instant::now(),
            finished: false,
        };
        start().finish(Ok(4));
        start().finish(Err("decode"));
        drop(start());
        let data = capture.0.lock().unwrap();
        assert_eq!(data.len(), 6);
        for (i, pair) in data.as_chunks::<2>().0.iter().enumerate() {
            assert_eq!(pair[0].0, DURATION);
            assert!(pair[0].1.parse::<f64>().unwrap() >= 0.);
            assert_eq!(pair[0].2, pair[1].2);
            let mut labels = vec![
                KeyValue::new("db.system.name", "oracle.db"),
                KeyValue::new("db.operation.name", "UPDATE"),
            ];
            if i == 0 {
                assert_eq!((&*pair[1].0, &*pair[1].1), (ROWS, "4"));
            } else {
                labels.push(KeyValue::new(
                    "error.type",
                    if i == 1 { "decode" } else { "cancelled" },
                ));
                assert_eq!((&*pair[1].0, &*pair[1].1), (ERRORS, "1"));
            }
            assert_eq!(pair[0].2, labels);
        }
    }

    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<String>>);
    impl Visit for Log {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.0
                .lock()
                .unwrap()
                .push_str(&format!("{}={value:?} ", field.name()));
        }
    }
    impl Subscriber for Log {
        fn enabled(&self, m: &Metadata<'_>) -> bool {
            m.target() == "arara_orm::sql"
        }
        fn new_span(&self, attrs: &Attributes<'_>) -> Id {
            attrs.record(&mut self.clone());
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, fields: &Record<'_>) {
            fields.record(&mut self.clone());
        }
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, e: &Event<'_>) {
            e.record(&mut self.clone());
        }
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    #[tokio::test]
    async fn tracing_omits_sql_and_error_text_and_preserves_results() {
        let log = Log::default();
        let _guard = tracing::subscriber::set_default(log.clone());
        let result = observe(
            Dialect::Postgres,
            "SELECT segredo FROM cliente_privado",
            async {
                Ok(Outcome {
                    affected: 3,
                    rows: vec![],
                })
            },
        )
        .await
        .unwrap();
        assert_eq!(result.affected, 3);
        let err = observe(
            Dialect::Oracle,
            "INSERT INTO usuario VALUES ('senha')",
            async { Err(Error::Migration("dado_confidencial".into())) },
        )
        .await
        .unwrap_err();
        assert!(matches!(err,Error::Migration(ref msg) if msg=="dado_confidencial"));
        let fields = log.0.lock().unwrap();
        for name in [
            "SELECT",
            "INSERT",
            "postgresql",
            "oracle.db",
            "affected=3",
            "failed=true",
            "migration",
        ] {
            assert!(fields.contains(name), "{fields}");
        }
        for secret in [
            "segredo",
            "cliente_privado",
            "usuario",
            "senha",
            "dado_confidencial",
        ] {
            assert!(!fields.contains(secret));
        }
    }

    #[cfg(any(feature = "postgres", feature = "oracle"))]
    async fn live(db: crate::Database) -> Result<()> {
        use crate::{Executor, Kind, Statement, Value};
        let sql = match db.dialect() {
            Dialect::Postgres => "SELECT CAST(7 AS BIGINT) AS etiqueta_privada",
            Dialect::Oracle => "SELECT CAST(7 AS NUMBER(19)) AS etiqueta_privada FROM DUAL",
        };
        let request = || Statement::new(sql.to_owned(), vec![], vec![Kind::I64]);
        let log = Log::default();
        let _guard = tracing::subscriber::set_default(log.clone());
        let outside = db.run(request()).await?;
        let inside = db.transaction(async |tx| tx.run(request()).await).await?;
        assert_eq!(outside.rows, [vec![Value::I64(7)]]);
        assert_eq!(outside, inside);
        let fields = log.0.lock().unwrap();
        assert_eq!(fields.matches("failed=false").count(), 2, "{fields}");
        assert_eq!(fields.matches("affected=1").count(), 2, "{fields}");
        assert!(!fields.contains("etiqueta_privada"));
        Ok(())
    }

    #[cfg(feature = "postgres")]
    #[tokio::test]
    #[ignore = "requer PostgreSQL de teste e ARARA_ORM_TEST=1"]
    async fn postgres_telemetry() -> Result<()> {
        assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
        live(crate::Database::from_postgres(
            crate::db::Postgres::from_env().await?,
        ))
        .await
    }
    #[cfg(feature = "oracle")]
    #[tokio::test]
    #[ignore = "requer Oracle Client, banco de teste e ARARA_ORM_TEST=1"]
    async fn oracle_telemetry() -> Result<()> {
        assert_eq!(std::env::var("ARARA_ORM_TEST").as_deref(), Ok("1"));
        live(crate::Database::from_oracle(
            crate::db::Oracle::from_env().await?,
        ))
        .await
    }
}
