//! Regras locais. Os clones observam a mesma versão publicada por [Flags::replace].
//! Passe somente atributos de identidade já verificados pela aplicação.
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env,
    sync::{Arc, RwLock},
};

#[derive(Debug, thiserror::Error)]
#[error("configuração de feature flags inválida")]
pub struct InvalidFlags;

#[derive(Deserialize)]
#[serde(untagged)]
enum Rule {
    Switch(bool),
    Target(Target),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    enabled: bool,
    #[serde(default)]
    tenants: Vec<String>,
    #[serde(default)]
    subjects: Vec<String>,
    percentage: Option<u8>,
}

type Rules = BTreeMap<String, Rule>;

#[derive(Clone, Default)]
pub struct Flags(Arc<RwLock<Rules>>);

pub(crate) fn valid_name(key: &str) -> bool {
    (1..=80).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

fn parse(json: &str) -> Result<Rules, InvalidFlags> {
    if json.len() > 65_536 {
        return Err(InvalidFlags);
    }
    let rules: Rules = serde_json::from_str(json).map_err(|_| InvalidFlags)?;
    if rules.len() > 256 {
        return Err(InvalidFlags);
    }
    for (key, rule) in &rules {
        if !valid_name(key) {
            return Err(InvalidFlags);
        }
        if let Rule::Target(t) = rule
            && (t.percentage.is_some_and(|v| v > 100)
                || t.tenants.iter().chain(&t.subjects).any(|s| {
                    s.is_empty() || s.len() > 256 || s.trim() != s || s.contains(char::is_control)
                }))
        {
            return Err(InvalidFlags);
        }
    }
    Ok(rules)
}

fn bucket(key: &str, tenant: Option<&str>, subject: &str) -> u32 {
    let mut hash = Sha256::new();
    for field in [key, tenant.unwrap_or_default(), subject] {
        hash.update((field.len() as u64).to_be_bytes());
        hash.update(field.as_bytes());
    }
    let digest = hash.finalize();
    u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 100
}

impl Flags {
    pub fn from_env() -> Result<Self, InvalidFlags> {
        match env::var("ARARA_FLAGS") {
            Ok(raw) => Self::from_json(&raw),
            Err(env::VarError::NotPresent) => Ok(Self::default()),
            Err(_) => Err(InvalidFlags),
        }
    }

    pub fn from_json(json: &str) -> Result<Self, InvalidFlags> {
        Ok(Self(Arc::new(RwLock::new(parse(json)?))))
    }

    /// Valida todas as regras antes de trocar a configuração em memória.
    pub fn replace(&self, json: &str) -> Result<(), InvalidFlags> {
        let rules = parse(json)?;
        *self.0.write().map_err(|_| InvalidFlags)? = rules;
        Ok(())
    }

    /// A regra deve estar ligada e todos os filtros informados devem coincidir.
    /// Uma porcentagem parcial requer um sujeito estável não vazio.
    pub fn enabled(&self, key: &str, tenant: Option<&str>, subject: Option<&str>) -> bool {
        let Ok(rules) = self.0.read() else {
            return false;
        };
        let t = match rules.get(key) {
            None => return false,
            Some(Rule::Switch(on)) => return *on,
            Some(Rule::Target(t)) => t,
        };
        if !t.enabled
            || (!t.tenants.is_empty() && !tenant.is_some_and(|v| t.tenants.iter().any(|s| s == v)))
            || (!t.subjects.is_empty()
                && !subject.is_some_and(|v| t.subjects.iter().any(|s| s == v)))
        {
            return false;
        }
        match t.percentage.unwrap_or(100) {
            0 => false,
            100 => true,
            p => subject
                .is_some_and(|sub| !sub.is_empty() && bucket(key, tenant, sub) < u32::from(p)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gates_and_unknown_flags_deny_by_default() {
        let f = Flags::from_json(
            r#"{"v2":{"enabled":true,"tenants":["acme"],"subjects":["42"]},"beta":false}"#,
        )
        .unwrap();
        assert!(!f.enabled("beta", None, None));
        assert!(!f.enabled("other", Some("acme"), Some("42")));
        assert!(f.enabled("v2", Some("acme"), Some("42")));
        assert!(!f.enabled("v2", Some("acme"), None));
        assert!(!f.enabled("v2", Some("bravo"), Some("42")));
        assert!(!f.enabled("v2", None, Some("42")));
    }

    #[test]
    fn invalid_reload_keeps_previous_snapshot() {
        let f = Flags::default();
        let clone = f.clone();
        f.replace(r#"{"x":true}"#).unwrap();
        for bad in [
            "null",
            r#"{"x":{"enabled":true,"percentage":101}}"#,
            r#"{"x":{"enabled":true,"tenant":"x"}}"#,
            r#"{"x":{"enabled":true,"subjects":[""]}}"#,
            r#"{"x y":true}"#,
        ] {
            assert!(f.replace(bad).is_err());
            assert!(clone.enabled("x", None, None));
        }
        f.replace("{}").unwrap();
        assert!(!clone.enabled("x", None, None));
    }

    #[test]
    fn independent_processes_make_stable_rollouts() {
        let config = r#"{"v2":{"enabled":true,"percentage":25}}"#;
        let first = Flags::from_json(config).unwrap();
        let second = Flags::from_json(config).unwrap();
        assert!(!first.enabled("v2", None, None));
        let mut count = 0;
        for i in 0..2000 {
            let id = i.to_string();
            let yes = first.enabled("v2", Some("one"), Some(&id));
            assert_eq!(yes, second.enabled("v2", Some("one"), Some(&id)));
            count += usize::from(yes);
        }
        assert!((425..575).contains(&count));
    }
}
