//! Execução PostgreSQL. O pool e a transação usam os mesmos binds e codecs.
//! A transação recebe a conexão já reservada e nunca volta ao pool.
use crate::{Error, Kind, Outcome, Result, Statement, Value};
use arara_db::{DbError, PgRow, PgTransaction, Postgres};
use chrono::NaiveDateTime;
use rust_decimal::Decimal;
use tokio_postgres::types::{FromSqlOwned, ToSql};

type Bind<'a> = &'a (dyn ToSql + Sync);

pub(crate) async fn run(db: &Postgres, stmt: &Statement) -> Result<Outcome> {
    let binds = encode(&stmt.params)?;
    if stmt.columns.is_empty() {
        let affected = db.execute(&stmt.sql, &binds).await?;
        return Ok(Outcome {
            rows: vec![],
            affected,
        });
    }
    decode(db.query(&stmt.sql, &binds).await?, &stmt.columns)
}

pub(crate) async fn run_tx(tx: &PgTransaction<'_>, stmt: &Statement) -> Result<Outcome> {
    let binds = encode(&stmt.params)?;
    if stmt.columns.is_empty() {
        let affected = tx
            .execute(stmt.sql.as_str(), &binds)
            .await
            .map_err(DbError::from)?;
        return Ok(Outcome {
            rows: vec![],
            affected,
        });
    }
    let rows = tx
        .query(stmt.sql.as_str(), &binds)
        .await
        .map_err(DbError::from)?;
    decode(rows, &stmt.columns)
}

// Os valores pertencem à instrução. Até os nulos mantêm o tipo SQL de origem.
fn encode(params: &[Value]) -> Result<Vec<Bind<'_>>> {
    params.iter().map(bind).collect()
}

fn bind(value: &Value) -> Result<Bind<'_>> {
    Ok(match value {
        Value::Null(kind) => match kind {
            Kind::I64 => &None::<i64>,
            Kind::I32 => &None::<i32>,
            Kind::Text => &None::<String>,
            Kind::Bool => &None::<bool>,
            Kind::F64 => &None::<f64>,
            Kind::Decimal => &None::<Decimal>,
            Kind::Timestamp => &None::<NaiveDateTime>,
            Kind::Bytes => &None::<Vec<u8>>,
            Kind::Uuid => &None::<crate::Uuid>,
            Kind::Json => &None::<crate::Json>,
        },
        Value::I64(v) => v,
        Value::I32(v) => v,
        Value::Text(v) => v,
        Value::Bool(v) => v,
        Value::F64(v) if !v.is_finite() => return Err(Error::Invalid("f64 não finito")),
        Value::F64(v) => v,
        Value::Decimal(v) => v,
        Value::Timestamp(v) => {
            let nanos = v.and_utc().timestamp_subsec_nanos();
            if nanos >= 1_000_000_000 || !nanos.is_multiple_of(1000) {
                return Err(Error::Invalid(
                    "timestamp fora da precisão de microssegundos",
                ));
            }
            v
        }
        Value::Bytes(v) => v,
        Value::Uuid(v) => v,
        Value::Json(v) => v,
    })
}

fn decode(rows: Vec<PgRow>, columns: &[Kind]) -> Result<Outcome> {
    let mut data = Vec::with_capacity(rows.len());
    for row in rows {
        if row.len() != columns.len() {
            return Err(Error::Decode);
        }
        let mut values = Vec::with_capacity(columns.len());
        for (i, &kind) in columns.iter().enumerate() {
            let value = match kind {
                Kind::I64 => field(&row, i, kind, Value::I64),
                Kind::I32 => field(&row, i, kind, Value::I32),
                Kind::Text => field(&row, i, kind, Value::Text),
                Kind::Bool => field(&row, i, kind, Value::Bool),
                Kind::F64 => field(&row, i, kind, Value::F64),
                Kind::Decimal => field(&row, i, kind, Value::Decimal),
                Kind::Timestamp => field(&row, i, kind, Value::Timestamp),
                Kind::Bytes => field(&row, i, kind, Value::Bytes),
                Kind::Uuid => field(&row, i, kind, Value::Uuid),
                Kind::Json => field(&row, i, kind, Value::Json),
            }?;
            values.push(value);
        }
        data.push(values);
    }
    Ok(Outcome {
        affected: data.len() as u64,
        rows: data,
    })
}

fn field<T: FromSqlOwned>(
    row: &PgRow,
    i: usize,
    kind: Kind,
    wrap: fn(T) -> Value,
) -> Result<Value> {
    let item: Option<T> = row.try_get(i).map_err(|_| Error::Decode)?;
    Ok(item.map_or(Value::Null(kind), wrap))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_rejects_fractional_microseconds_and_nonfinite_values() {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let valid = date.and_hms_micro_opt(1, 2, 3, 456_789).unwrap();
        let invalid = date.and_hms_nano_opt(1, 2, 3, 456_789_001).unwrap();
        assert!(bind(&Value::Timestamp(valid)).is_ok());
        assert!(bind(&Value::Timestamp(invalid)).is_err());
        assert!(bind(&Value::F64(f64::NAN)).is_err());
        assert!(bind(&Value::F64(f64::INFINITY)).is_err());
        assert!(bind(&Value::F64(0.5)).is_ok());
    }

    #[tokio::test]
    #[ignore = "requer PostgreSQL em ARARA_POSTGRES_URL"]
    async fn postgres_roundtrip_types() -> Result<()> {
        let db = Postgres::from_env().await?;
        let cols = vec![
            Kind::I64,
            Kind::I32,
            Kind::Text,
            Kind::Bool,
            Kind::F64,
            Kind::Decimal,
            Kind::Timestamp,
            Kind::Bytes,
            Kind::Uuid,
            Kind::Json,
            Kind::Json,
            Kind::Json,
        ];
        let values = vec![
            Value::I64(i64::MAX),
            Value::I32(i32::MIN),
            Value::Text("Arara d'água 🦜".into()),
            Value::Bool(true),
            Value::F64(0.5),
            Value::Decimal(Decimal::from_str_exact("9007199254740993.000002").unwrap()),
            Value::Timestamp(
                chrono::NaiveDate::from_ymd_opt(2026, 1, 1)
                    .unwrap()
                    .and_hms_micro_opt(1, 2, 3, 456_789)
                    .unwrap(),
            ),
            Value::Bytes(vec![0, 255, 1, 0]),
            Value::Uuid(crate::Uuid::from_bytes([0x12; 16])),
            Value::Json(serde_json::json!({"itens":[1,"Açaí",null]})),
            Value::Json(crate::Json::Null),
            Value::Json(crate::Json::Bool(true)),
        ];
        let nulls = cols.iter().copied().map(Value::Null).collect::<Vec<_>>();
        for params in [values, nulls] {
            let stmt = Statement {
                sql: "SELECT $1::bigint, $2::integer, $3::text, $4::boolean, $5::double precision, $6::numeric, $7::timestamp(6), $8::bytea, $9::uuid, $10::jsonb, $11::jsonb, $12::jsonb".into(),
                params, columns: cols.clone(), returning: false,
            };
            let result = run(&db, &stmt).await?;
            assert_eq!(result.affected, 1);
            assert_eq!(result.rows, vec![stmt.params]);
        }
        Ok(())
    }
}
