//! Adaptação dos valores do ORM ao OCI. Este executor é chamado dentro da
//! tarefa bloqueante do driver e nunca adquire outra conexão.
use crate::{Error, Kind, Outcome, Result, Statement, Value};
use arara_db::OracleSession;
use oracle::{
    Connection, Row, SqlValue,
    sql_type::{FromSql, OracleType, ToSql},
};
use rust_decimal::Decimal;

pub(crate) fn run(conn: &OracleSession<'_>, stmt: &Statement) -> Result<Outcome> {
    let params = stmt
        .params
        .iter()
        .map(Bind::new)
        .collect::<Result<Vec<_>>>()?;
    let binds: Vec<&dyn ToSql> = params.iter().map(|v| v as &dyn ToSql).collect();

    if stmt.returning {
        if !matches!(stmt.columns.as_slice(), [Kind::I64]) {
            return Err(Error::Invalid("RETURNING Oracle exige um único id i64"));
        }
        let id = conn.insert_returning_i64(&stmt.sql, &binds)?;
        return Ok(Outcome {
            rows: vec![vec![Value::I64(id)]],
            affected: 1,
        });
    }
    if stmt.columns.is_empty() {
        return Ok(Outcome {
            rows: Vec::new(),
            affected: conn.execute(&stmt.sql, &binds)?,
        });
    }
    let rows = conn.query_map(&stmt.sql, &binds, stmt.columns.len(), |row| {
        stmt.columns
            .iter()
            .enumerate()
            .map(|(index, kind)| decode(row, index, *kind))
            .collect::<Result<Vec<_>>>()
    })?;
    Ok(Outcome {
        affected: rows.len() as u64,
        rows,
    })
}

/// O tipo do bind é explícito, inclusive para NULL. O driver representa
/// NUMBER como dígitos decimais, sem precisar de CAST ou de conversão NLS.
struct Bind<'a> {
    value: &'a Value,
    ty: OracleType,
    // Preparado uma única vez para calcular o tamanho e fazer o bind.
    json: String,
}

impl<'a> Bind<'a> {
    fn new(value: &'a Value) -> Result<Self> {
        let mut json = String::new();
        let ty = match value {
            Value::Null(kind) => match kind {
                Kind::Text => OracleType::Varchar2(1),
                Kind::Bytes => OracleType::Raw(1),
                Kind::Uuid => OracleType::Raw(16),
                Kind::Json => OracleType::Varchar2(1),
                Kind::Timestamp => OracleType::Timestamp(6),
                Kind::F64 => OracleType::BinaryDouble,
                Kind::Bool | Kind::I32 | Kind::I64 | Kind::Decimal => OracleType::Number(0, 0),
            },
            Value::Text(v) => OracleType::Varchar2(bind_size(v.len())?),
            Value::Bytes(v) => OracleType::Raw(bind_size(v.len())?),
            Value::Uuid(_) => OracleType::Raw(16),
            Value::Json(v) => {
                json = json_text(v)?;
                OracleType::Varchar2(bind_size(json.len())?)
            }
            Value::Timestamp(v) => {
                let nanos = v.and_utc().timestamp_subsec_nanos();
                if nanos >= 1_000_000_000 || !nanos.is_multiple_of(1000) {
                    return Err(Error::Invalid(
                        "timestamp fora da precisão de microssegundos",
                    ));
                }
                OracleType::Timestamp(6)
            }
            Value::F64(v) if !v.is_finite() => return Err(Error::Invalid("f64 não finito")),
            Value::F64(_) => OracleType::BinaryDouble,
            Value::Bool(_) | Value::I32(_) | Value::I64(_) | Value::Decimal(_) => {
                OracleType::Number(0, 0)
            }
        };
        Ok(Self { value, ty, json })
    }
}

// Oracle 19c reconhece objetos e arrays com IS JSON. O CHECK também aceita
// explicitamente o texto "null", que representa um JSON nulo, distinto do SQL NULL.
fn json_text(v: &crate::Json) -> Result<String> {
    if !v.is_object() && !v.is_array() && !v.is_null() {
        return Err(Error::Invalid(
            "no Oracle use objeto, array ou null na raiz do JSON",
        ));
    }
    let text = serde_json::to_string(v).map_err(|_| Error::Invalid("JSON inválido"))?;
    if text.len() > 4000 {
        return Err(Error::Invalid("JSON maior que 4000 bytes no Oracle"));
    }
    Ok(text)
}

fn bind_size(len: usize) -> Result<u32> {
    if len == 0 {
        return Err(Error::Invalid(
            "texto ou RAW vazio no Oracle. Use NULL explícito",
        ));
    }
    len.try_into()
        .map_err(|_| Error::Invalid("bind Oracle muito grande"))
}

impl ToSql for Bind<'_> {
    fn oratype(&self, _conn: &Connection) -> oracle::Result<OracleType> {
        Ok(self.ty.clone())
    }
    fn to_sql(&self, val: &mut SqlValue<'_>) -> oracle::Result<()> {
        match self.value {
            Value::Null(_) => self.ty.to_sql(val),
            Value::I64(v) => v.to_sql(val),
            Value::I32(v) => v.to_sql(val),
            Value::Bool(v) => i32::from(*v).to_sql(val),
            Value::Text(v) => v.to_sql(val),
            Value::F64(v) => v.to_sql(val),
            Value::Decimal(v) => decimal_bind(*v).to_sql(val),
            Value::Timestamp(v) => v.to_sql(val),
            Value::Bytes(v) => v.to_sql(val),
            Value::Uuid(v) => v.as_bytes().to_sql(val),
            Value::Json(_) => self.json.to_sql(val),
        }
    }
}

// O scanner de NUMBER do driver 0.6.3 acumula cada sequência de dígitos num
// u64. Dividir a mantissa em dois grupos de até 15 dígitos evita overflow
// mesmo com as verificações de debug. O expoente restaura a escala exata.
fn decimal_bind(number: Decimal) -> String {
    let mantissa = Decimal::from_i128_with_scale(number.mantissa(), 14);
    let exponent = 14 - number.scale() as i32;
    format!("{mantissa}E{exponent}")
}

fn field<T: FromSql>(row: &Row, index: usize) -> Result<Option<T>> {
    row.get::<_, Option<T>>(index).map_err(|_| Error::Decode)
}

fn boolean(number: i32) -> Result<bool> {
    match number {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(Error::Decode),
    }
}

fn decimal(raw: &str) -> Result<Decimal> {
    Decimal::from_str_exact(raw).map_err(|_| Error::Decode)
}

fn uuid(raw: &[u8]) -> Result<crate::Uuid> {
    crate::Uuid::from_slice(raw).map_err(|_| Error::Decode)
}

fn parse_json(text: &str) -> Result<crate::Json> {
    let doc: crate::Json = serde_json::from_str(text).map_err(|_| Error::Decode)?;
    if !doc.is_object() && !doc.is_array() && !doc.is_null() {
        return Err(Error::Decode);
    }
    Ok(doc)
}

fn decode(row: &Row, index: usize, kind: Kind) -> Result<Value> {
    let value = match kind {
        Kind::I64 => field(row, index)?.map(Value::I64),
        Kind::I32 => field(row, index)?.map(Value::I32),
        Kind::Text => field(row, index)?.map(Value::Text),
        Kind::Bool => field(row, index)?
            .map(boolean)
            .transpose()?
            .map(Value::Bool),
        Kind::F64 => field(row, index)?.map(Value::F64),
        Kind::Decimal => {
            if !matches!(
                row.column_info()[index].oracle_type(),
                OracleType::Number(_, _)
            ) {
                return Err(Error::Decode);
            }
            field::<String>(row, index)?
                .as_deref()
                .map(decimal)
                .transpose()?
                .map(Value::Decimal)
        }
        Kind::Timestamp => {
            if !matches!(
                row.column_info()[index].oracle_type(),
                OracleType::Date | OracleType::Timestamp(_)
            ) {
                return Err(Error::Decode);
            }
            field(row, index)?.map(Value::Timestamp)
        }
        Kind::Bytes => field(row, index)?.map(Value::Bytes),
        Kind::Uuid => {
            if !matches!(row.column_info()[index].oracle_type(), OracleType::Raw(_)) {
                return Err(Error::Decode);
            }
            field::<Vec<u8>>(row, index)?
                .as_deref()
                .map(uuid)
                .transpose()?
                .map(Value::Uuid)
        }
        Kind::Json => {
            if !matches!(
                row.column_info()[index].oracle_type(),
                OracleType::Varchar2(_)
            ) {
                return Err(Error::Decode);
            }
            field::<String>(row, index)?
                .as_deref()
                .map(parse_json)
                .transpose()?
                .map(Value::Json)
        }
    };
    Ok(value.unwrap_or(Value::Null(kind)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_bindings_preserve_nulls_and_byte_lengths() {
        for kind in [Kind::I32, Kind::I64, Kind::Decimal, Kind::Bool] {
            assert!(matches!(
                Bind::new(&Value::Null(kind)).unwrap().ty,
                OracleType::Number(0, 0)
            ));
        }
        assert!(matches!(
            Bind::new(&Value::Null(Kind::Text)).unwrap().ty,
            OracleType::Varchar2(_)
        ));
        assert!(matches!(
            Bind::new(&Value::Null(Kind::Timestamp)).unwrap().ty,
            OracleType::Timestamp(6)
        ));
        assert!(matches!(
            Bind::new(&Value::Null(Kind::F64)).unwrap().ty,
            OracleType::BinaryDouble
        ));
        assert!(matches!(
            Bind::new(&Value::Null(Kind::Bytes)).unwrap().ty,
            OracleType::Raw(_)
        ));
        assert!(matches!(
            Bind::new(&Value::Text("aç".into())).unwrap().ty,
            OracleType::Varchar2(3)
        ));
        assert!(matches!(
            Bind::new(&Value::Bytes(vec![0, 255])).unwrap().ty,
            OracleType::Raw(2)
        ));
        assert!(Bind::new(&Value::Text(String::new())).is_err());
        assert!(Bind::new(&Value::Bytes(Vec::new())).is_err());
        assert!(Bind::new(&Value::F64(f64::INFINITY)).is_err());
        let day = chrono::NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        let valid = day.and_hms_micro_opt(23, 59, 59, 123456).unwrap();
        let invalid = day.and_hms_nano_opt(23, 59, 59, 123456789).unwrap();
        assert!(Bind::new(&Value::Timestamp(valid)).is_ok());
        assert!(Bind::new(&Value::Timestamp(invalid)).is_err());
    }

    #[test]
    fn uuid_binds_use_raw_bytes_in_network_order() {
        let id = crate::Uuid::from_u128(0x00112233_4455_6677_8899_aabbccddeeff);
        for val in [Value::Uuid(id), Value::Null(Kind::Uuid)] {
            assert!(matches!(Bind::new(&val).unwrap().ty, OracleType::Raw(16)));
        }
        assert_eq!(
            uuid(&[
                0, 17, 34, 51, 68, 85, 102, 119, 136, 153, 170, 187, 204, 221, 238, 255
            ])
            .unwrap(),
            id
        );
        assert!(uuid(&[0; 15]).is_err());
        assert!(uuid(&[0; 17]).is_err());
    }

    #[test]
    fn oracle_json_checks_document_shape_null_and_utf8_byte_limit() -> Result<()> {
        let sql_null = Value::Null(Kind::Json);
        let json_null = Value::Json(crate::Json::Null);
        let absent = Bind::new(&sql_null)?;
        let explicit = Bind::new(&json_null)?;
        assert!(matches!(absent.ty, OracleType::Varchar2(1)));
        assert!(matches!(explicit.ty, OracleType::Varchar2(4)));
        assert!(absent.json.is_empty());
        assert_eq!(explicit.json, "null");
        assert_eq!(parse_json(&explicit.json)?, crate::Json::Null);
        let object = serde_json::json!({"nota":null,"a":[true,1,"d'água"]});
        assert_eq!(parse_json(&json_text(&object)?)?, object);
        let full = Value::Json(serde_json::json!(["ç".repeat(1998)]));
        assert!(matches!(Bind::new(&full)?.ty, OracleType::Varchar2(4000)));
        assert!(Bind::new(&Value::Json(serde_json::json!(["ç".repeat(1999)]))).is_err());
        for scalar in [
            crate::Json::from(true),
            crate::Json::from(123),
            crate::Json::from("texto"),
        ] {
            assert!(json_text(&scalar).is_err());
            assert!(parse_json(&scalar.to_string()).is_err());
        }
        assert!(parse_json("{").is_err());
        Ok(())
    }

    #[test]
    fn number_is_exact_and_boolean_is_strict() {
        for raw in [
            "9007199254740993.0102",
            "-0.0000000000000000000000000001",
            "79228162514264337593543950335",
        ] {
            let number = decimal(raw).unwrap();
            assert_eq!(number.to_string(), raw);
            assert_eq!(
                Decimal::from_scientific(&decimal_bind(number)).unwrap(),
                number
            );
            assert!(matches!(
                Bind::new(&Value::Decimal(number)).unwrap().ty,
                OracleType::Number(0, 0)
            ));
        }
        assert!(decimal("79228162514264337593543950336").is_err());
        assert!(decimal("0.00000000000000000000000000001").is_err());
        assert!(!boolean(0).unwrap());
        assert!(boolean(1).unwrap());
        assert!(boolean(2).is_err() && boolean(-1).is_err());
    }

    #[test]
    fn every_decimal_scale_fits_the_number_scanner() {
        for scale in 0..=Decimal::MAX_SCALE {
            for mantissa in [0, 1, -1, Decimal::MAX.mantissa(), Decimal::MIN.mantissa()] {
                let n = Decimal::from_i128_with_scale(mantissa, scale);
                let encoded = decimal_bind(n);
                assert!(
                    encoded
                        .split(['-', '.', 'E'])
                        .all(|group| group.len() <= 15)
                );
                assert_eq!(Decimal::from_scientific(&encoded).unwrap(), n);
            }
        }
    }

    /// Testa os binds em uma sessão real, sem criar objetos no esquema.
    #[tokio::test]
    #[ignore = "exige Oracle Client e conexão configurada em ARARA_ORACLE_*"]
    async fn oracle_values_live() -> Result<()> {
        use chrono::NaiveDate;
        let pool = arara_db::Oracle::from_env().await?;
        let instant = NaiveDate::from_ymd_opt(2024, 2, 29)
            .unwrap()
            .and_hms_micro_opt(23, 59, 58, 123456)
            .unwrap();
        let expected = vec![
            Value::I64(i64::MAX),
            Value::I32(i32::MIN),
            Value::Text("Açaí d'água".into()),
            Value::Bool(true),
            Value::F64(1.25),
            Value::Decimal(decimal("-9007199254740993.0102")?),
            Value::Timestamp(instant),
            Value::Bytes(vec![0, 127, 255]),
            Value::Null(Kind::Text),
            Value::Null(Kind::Decimal),
            Value::Decimal(Decimal::MAX),
            Value::Decimal(Decimal::from_i128_with_scale(1, 28)),
            Value::Uuid(crate::Uuid::from_bytes([0x12; 16])),
            Value::Json(serde_json::json!({"itens":[1,"Açaí",null]})),
            Value::Null(Kind::Uuid),
            Value::Null(Kind::Json),
            Value::Json(crate::Json::Null),
        ];
        let stmt = Statement {
            sql: "SELECT CAST(:1 AS NUMBER(19)), CAST(:2 AS NUMBER(10)), \
                         CAST(:3 AS VARCHAR2(80 CHAR)), CAST(:4 AS NUMBER(1)), \
                         CAST(:5 AS BINARY_DOUBLE), CAST(:6 AS NUMBER(28,4)), \
                         CAST(:7 AS TIMESTAMP(6)), CAST(:8 AS RAW(8)), \
                         CAST(:9 AS VARCHAR2(10)), CAST(:10 AS NUMBER(28,4)), \
                         CAST(:11 AS NUMBER(29,0)), CAST(:12 AS NUMBER(28,28)), \
                         CAST(:13 AS RAW(16)), CAST(:14 AS VARCHAR2(4000)), \
                         CAST(:15 AS RAW(16)), CAST(:16 AS VARCHAR2(4000)), \
                         CAST(:17 AS VARCHAR2(4000)) FROM dual"
                .into(),
            params: expected.clone(),
            columns: vec![
                Kind::I64,
                Kind::I32,
                Kind::Text,
                Kind::Bool,
                Kind::F64,
                Kind::Decimal,
                Kind::Timestamp,
                Kind::Bytes,
                Kind::Text,
                Kind::Decimal,
                Kind::Decimal,
                Kind::Decimal,
                Kind::Uuid,
                Kind::Json,
                Kind::Uuid,
                Kind::Json,
                Kind::Json,
            ],
            returning: false,
        };
        let result = pool.read(move |conn| Ok(run(conn, &stmt))).await??;
        assert_eq!(result.affected, 1);
        assert_eq!(result.rows, [expected]);
        Ok(())
    }
}
