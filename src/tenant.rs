//! Associação explícita entre uma identidade do Keycloak e um schema do banco.
//! O valor do cabeçalho seleciona uma entrada configurada. Nunca é usado como SQL.
use crate::keycloak::Principal;
use axum::{
    Json,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use std::{
    collections::{BTreeMap, HashSet},
    env,
    sync::Arc,
};

/// Escopo resolvido depois da autorização. No modo simples não há schema explícito.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tenant {
    id: Arc<str>,
    schema: Option<Arc<str>>,
}

impl Tenant {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn schema(&self) -> Option<&str> {
        self.schema.as_deref()
    }

    pub(crate) fn single() -> Self {
        Self {
            id: "default".into(),
            schema: None,
        }
    }
    pub(crate) fn namespace(&self) -> String {
        format!("{}:{}", self.id(), self.schema().unwrap_or(""))
    }
}

/// Lista de tenants permitidos. Vazia apenas no modo sem multi-tenancy.
#[derive(Default, Clone)]
pub struct Tenants(Arc<BTreeMap<String, Tenant>>);

#[derive(Debug, thiserror::Error)]
#[error("ARARA_TENANTS deve listar pares tenant:schema únicos, em minúsculas")]
pub struct ConfigError;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum Rejection {
    #[error("informe um único X-Tenant-ID válido quando multi-tenancy estiver ativo")]
    Header,
    #[error("acesso ao tenant negado")]
    Forbidden,
}

impl IntoResponse for Rejection {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Header => StatusCode::BAD_REQUEST,
            Self::Forbidden => StatusCode::FORBIDDEN,
        };
        (status, Json(serde_json::json!({"erro":self.to_string()}))).into_response()
    }
}

fn valid(name: &str, dash: bool) -> bool {
    name.len() <= 63
        && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || (dash && b == b'-')
        })
}

impl Tenants {
    /// Exemplo de configuração: `acme:loja_a,bravo:loja_b`.
    pub fn parse(config: &str) -> Result<Self, ConfigError> {
        let mut map = BTreeMap::new();
        let mut schemas = HashSet::new();
        for pair in config.split(',') {
            let (id, schema) = pair.trim().split_once(':').ok_or(ConfigError)?;
            // O nome de recurso "tenant" não deve transformar uma ação em acesso a um schema.
            if matches!(id, "read" | "write" | "delete")
                || !valid(id, true)
                || !valid(schema, false)
                || map.contains_key(id)
                || !schemas.insert(schema)
                || schema.starts_with("pg_")
                || matches!(schema, "public" | "sys" | "system" | "information_schema")
            {
                return Err(ConfigError);
            }
            map.insert(
                id.to_owned(),
                Tenant {
                    id: id.into(),
                    schema: Some(schema.into()),
                },
            );
        }
        Ok(Self(Arc::new(map)))
    }

    pub fn from_env() -> Result<Self, ConfigError> {
        match env::var("ARARA_TENANTS") {
            Ok(config) => Self::parse(&config),
            Err(env::VarError::NotPresent) => Ok(Self::default()),
            Err(_) => Err(ConfigError),
        }
    }

    pub fn enabled(&self) -> bool {
        !self.0.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = &Tenant> {
        self.0.values()
    }

    /// Exige o papel de cliente `tenant:<id>`. Uma entrada desconhecida e
    /// uma existente sem permissão produzem o mesmo erro.
    pub fn resolve(
        &self,
        headers: &HeaderMap,
        user: Option<&Principal>,
    ) -> Result<Tenant, Rejection> {
        let mut values = headers.get_all("x-tenant-id").iter();
        let first = values.next();
        if !self.enabled() && first.is_none() {
            return Ok(Tenant::single());
        }
        let id = first
            .and_then(|v| v.to_str().ok())
            .ok_or(Rejection::Header)?;
        if !self.enabled() || values.next().is_some() || !valid(id, true) {
            return Err(Rejection::Header);
        }
        if !user.is_some_and(|p| p.has_client_role(&format!("tenant:{id}"))) {
            return Err(Rejection::Forbidden);
        }
        self.0.get(id).cloned().ok_or(Rejection::Forbidden)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_or_aliased_schemas_are_rejected() {
        for raw in [
            "",
            "a:loja,b:loja",
            "a:x,a:y",
            "a:b.c",
            "read:loja",
            "delete:loja",
            "write:loja",
            "x:public",
            "x:pg_catalog",
            "a:Loja",
            "a:a;drop",
            "a:",
            "1x:loja",
            "x:y,",
            "a:loja-b",
        ] {
            assert!(Tenants::parse(raw).is_err(), "{raw}");
        }
        assert_eq!(
            Tenants::parse("acme-1:loja_a,bravo:loja_b")
                .unwrap()
                .iter()
                .count(),
            2
        );
    }
    #[test]
    fn no_fallback_on_missing_duplicate_or_unauthorized_headers() {
        let enabled = Tenants::parse("acme:loja_a").unwrap();
        let mut headers = HeaderMap::new();
        assert!(
            Tenants::default()
                .resolve(&headers, None)
                .unwrap()
                .schema()
                .is_none()
        );
        assert_eq!(enabled.resolve(&headers, None), Err(Rejection::Header));
        headers.append("x-tenant-id", "acme".parse().unwrap());
        assert_eq!(enabled.resolve(&headers, None), Err(Rejection::Forbidden));
        assert_eq!(
            Tenants::default().resolve(&headers, None),
            Err(Rejection::Header)
        );
        headers.append("x-tenant-id", "acme".parse().unwrap());
        assert_eq!(enabled.resolve(&headers, None), Err(Rejection::Header));
    }
}
