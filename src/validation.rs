//! Validação de DTOs JSON antes da execução do handler.
//!
//! ```
//! use arara::{App, validation::{Validate, Validated, ValidationErrors}};
//! use serde::Deserialize;
//!
//! #[derive(Deserialize)]
//! #[serde(deny_unknown_fields)]
//! struct Cadastro {
//!     nome: String,
//!     idade: i64,
//! }
//!
//! impl Validate for Cadastro {
//!     fn validate(&self) -> Result<(), ValidationErrors> {
//!         let mut errors = ValidationErrors::default();
//!         errors.text("nome", &self.nome, 1, 120);
//!         errors.integer("idade", self.idade, 0, 120);
//!         errors.finish()
//!     }
//! }
//!
//! async fn cadastrar(Validated(dados): Validated<Cadastro>) -> String {
//!     dados.nome
//! }
//! let app = App::new().post("/cadastros", cadastrar);
//! ```

use std::collections::BTreeMap;

use axum::{
    Json,
    extract::{FromRequest, Request, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::de::DeserializeOwned;
use serde_json::{json, value::RawValue};

/// Regras de negócio do DTO, reutilizáveis também fora de uma rota HTTP.
pub trait Validate {
    fn validate(&self) -> Result<(), ValidationErrors>;
}

/// Violações acumuladas por campo. A resposta HTTP usa o status 422.
#[derive(Debug, Default, thiserror::Error)]
#[error("dados inválidos")]
pub struct ValidationErrors {
    fields: BTreeMap<&'static str, Vec<String>>,
}

impl ValidationErrors {
    /// Registra uma regra personalizada. A mensagem será entregue ao cliente.
    pub fn add(&mut self, field: &'static str, message: impl Into<String>) {
        self.fields.entry(field).or_default().push(message.into());
    }

    pub fn fields(&self) -> &BTreeMap<&'static str, Vec<String>> {
        &self.fields
    }

    /// Texto obrigatório, sem NUL. Os limites inclusivos contam valores escalares Unicode.
    pub fn text(&mut self, field: &'static str, value: &str, min: usize, max: usize) {
        if value.trim().is_empty() {
            self.add(field, "obrigatório");
        } else if value.contains('\0') {
            self.add(field, "não pode conter NUL");
        } else if !(min..=max).contains(&value.chars().count()) {
            self.add(
                field,
                format!("comprimento permitido de {min} a {max} caracteres"),
            );
        }
    }

    /// Inteiro entre os limites inclusivos.
    pub fn integer(&mut self, field: &'static str, value: i64, min: i64, max: i64) {
        if !(min..=max).contains(&value) {
            self.add(field, format!("valor permitido de {min} a {max}"));
        }
    }

    /// Verificação sintática de endereços ASCII comuns com domínio completo.
    pub fn email(&mut self, field: &'static str, value: &str) {
        if !is_email(value) {
            self.add(field, "e-mail inválido");
        }
    }

    /// Conclui a validação e retorna todas as violações de uma vez.
    pub fn finish(self) -> Result<(), Self> {
        if self.fields.is_empty() {
            Ok(())
        } else {
            Err(self)
        }
    }
}

fn is_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    value.len() <= 254
        && (1..=64).contains(&local.len())
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~.".contains(&b))
        && domain.contains('.')
        && domain.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

impl IntoResponse for ValidationErrors {
    fn into_response(self) -> Response {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"erro": self.to_string(), "campos": self.fields})),
        )
            .into_response()
    }
}

/// Extrai e valida um objeto JSON. Use como último argumento do handler.
pub struct Validated<T>(pub T);

impl<T, S> FromRequest<S> for Validated<T>
where
    T: DeserializeOwned + Validate,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        // RawValue valida a sintaxe sem perder chaves duplicadas. Desserializar
        // diretamente um struct também aceitaria um array de valores posicionais.
        let Json(raw) = Json::<Box<RawValue>>::from_request(req, state)
            .await
            .map_err(reject_json)?;
        if !raw.get().starts_with('{') {
            return Err(invalid_shape());
        }
        let dto: T = serde_json::from_str(raw.get()).map_err(|error| {
            if error.is_data() {
                invalid_shape()
            } else {
                invalid_json(StatusCode::BAD_REQUEST)
            }
        })?;
        dto.validate().map_err(IntoResponse::into_response)?;
        Ok(Self(dto))
    }
}

fn invalid_shape() -> Response {
    // Erros do Serde podem conter valores privados ou nomes de campos arbitrários.
    let mut errors = ValidationErrors::default();
    errors.add("$", "campos ou tipos incompatíveis com o objeto esperado");
    errors.into_response()
}

fn reject_json(error: JsonRejection) -> Response {
    if matches!(error, JsonRejection::JsonDataError(_)) {
        invalid_shape()
    } else {
        invalid_json(error.status())
    }
}

fn invalid_json(status: StatusCode) -> Response {
    let message = match status {
        StatusCode::UNSUPPORTED_MEDIA_TYPE => "esperado Content-Type application/json",
        StatusCode::PAYLOAD_TOO_LARGE => "corpo da requisição muito grande",
        _ => "JSON inválido",
    };
    (status, Json(json!({"erro": message}))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::{Body, to_bytes},
        extract::DefaultBodyLimit,
        http::header::CONTENT_TYPE,
        routing::post,
    };
    use serde::Deserialize;
    use serde_json::Value;
    use tower::ServiceExt;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Cadastro {
        nome: String,
        idade: i64,
    }

    impl Validate for Cadastro {
        fn validate(&self) -> Result<(), ValidationErrors> {
            let mut errors = ValidationErrors::default();
            errors.text("nome", &self.nome, 1, 3);
            errors.integer("idade", self.idade, 0, 120);
            errors.finish()
        }
    }

    async fn request(body: &str, content_type: &str, limit: usize) -> (StatusCode, Value) {
        let response = Router::new()
            .route(
                "/",
                post(|Validated(_): Validated<Cadastro>| async { Json(true) }),
            )
            .layer(DefaultBodyLimit::max(limit))
            .oneshot(
                Request::post("/")
                    .header(CONTENT_TYPE, content_type)
                    .body(Body::from(body.to_owned()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.headers()[CONTENT_TYPE], "application/json");
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn accepts_unicode_and_inclusive_limits() {
        for body in [
            r#" {"nome":"ê","idade":0}"#,
            r#"{"nome":"a🦜ó","idade":120}"#,
        ] {
            assert_eq!(
                request(body, "application/vnd.arara+json; charset=utf-8", 128).await,
                (StatusCode::OK, json!(true))
            );
        }
    }

    #[tokio::test]
    async fn collects_violations_without_echoing_values() {
        for nome in ["", " \t", "a\0b", "abcd"] {
            let body = json!({"nome":nome, "idade":-888}).to_string();
            let (status, result) = request(&body, "application/json", 128).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(result["erro"], "dados inválidos");
            assert!(result["campos"]["nome"][0].is_string());
            assert!(result["campos"]["idade"][0].is_string());
            assert!(!result.to_string().contains("-888"));
        }
    }

    #[tokio::test]
    async fn rejects_arrays_unknown_duplicate_missing_and_mistyped_fields() {
        for body in [
            r#"["Ana",22]"#,
            r#"{"nome":"Ana","idade":22,"segredo":true}"#,
            r#"{"nome":"Ana","idade":22,"idade":23}"#,
            r#"{"nome":"Ana"}"#,
            r#"{"nome":"Ana","idade":"segredo"}"#,
            r#"{"nome":null,"idade":22}"#,
        ] {
            let (status, result) = request(body, "application/json", 128).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert!(result["campos"]["$"][0].is_string());
            assert!(!result.to_string().contains("segredo"));
        }
    }

    #[tokio::test]
    async fn preserves_media_syntax_and_size_statuses() {
        for (body, media, limit, expected) in [
            ("{", "application/json", 128, StatusCode::BAD_REQUEST),
            ("{} {}", "application/json", 128, StatusCode::BAD_REQUEST),
            ("{}", "text/plain", 128, StatusCode::UNSUPPORTED_MEDIA_TYPE),
            ("{}", "application/json", 1, StatusCode::PAYLOAD_TOO_LARGE),
        ] {
            let (status, result) = request(body, media, limit).await;
            assert_eq!(status, expected);
            assert!(result["erro"].is_string());
            assert!(result.get("campos").is_none());
        }
    }

    #[test]
    fn supports_common_emails_and_custom_rules() {
        let mut errors = ValidationErrors::default();
        errors.email("email", "teste.1+loja@sub-dom.exemplo.org");
        assert!(errors.fields().is_empty());
        for value in [
            "x",
            "a@b",
            "a@@b.co",
            "a..b@a.co",
            "x y@a.co",
            "x@-y.co",
            "x@y..co",
        ] {
            errors.email("email", value);
        }
        errors.add("email", "domínio indisponível");
        assert_eq!(errors.finish().unwrap_err().fields()["email"].len(), 8);
    }
}
