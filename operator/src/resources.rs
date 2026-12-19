//! Esquema da aplicação e campos gerenciados pelo controlador.
use crate::{Error, Result};
use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value, json};

pub const VERSION: &str = "arara.dev/v1alpha1";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Spec {
    image: String,
    #[serde(default = "default_replicas")]
    replicas: u32,
    runtime_secret: String,
    migration_secret: String,
    database_files_secret: Option<String>,
    keycloak: Keycloak,
    #[serde(default)]
    audit: bool,
    #[serde(default)]
    event_store: bool,
    #[serde(default)]
    portal: bool,
    #[serde(default)]
    graphql: bool,
}

fn default_replicas() -> u32 {
    2
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Keycloak {
    issuer: String,
    audience: String,
    client_id: String,
}

pub fn dns_label(name: &str, max: usize) -> bool {
    !name.is_empty()
        && name.len() <= max
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Spec {
    fn parse(value: &Value) -> Result<Self> {
        let s: Self = serde_json::from_value(value.clone()).map_err(|_| Error::InvalidSpec)?;
        let k = &s.keycloak;
        let issuer = Url::parse(&k.issuer).map_err(|_| Error::InvalidSpec)?;
        if s.runtime_secret == s.migration_secret
            || !dns_label(&s.runtime_secret, 63)
            || !dns_label(&s.migration_secret, 63)
            || s.database_files_secret.as_ref().is_some_and(|f| {
                !dns_label(f, 63) || f == &s.runtime_secret || f == &s.migration_secret
            })
            || !(1..=1000).contains(&s.replicas)
            || s.image.is_empty()
            || s.image.len() > 512
            || !s
                .image
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"./_-:@".contains(&b))
            || issuer.scheme() != "https"
            || issuer.as_str() != k.issuer
            || k.issuer.ends_with('/')
            || issuer.query().is_some()
            || issuer.fragment().is_some()
            || !issuer.username().is_empty()
            || issuer.password().is_some()
            || [&k.issuer, &k.audience, &k.client_id].iter().any(|v| {
                v.is_empty()
                    || v.trim() != v.as_str()
                    || v.contains('$')
                    || v.contains(char::is_control)
            })
        {
            return Err(Error::InvalidSpec);
        }
        Ok(s)
    }
}

pub struct Desired {
    pub deployment: Value,
    pub service: Value,
}

impl Desired {
    pub fn new(app: &Value) -> Result<Self> {
        let name = app["metadata"]["name"].as_str().ok_or(Error::InvalidSpec)?;
        let uid = app["metadata"]["uid"].as_str().ok_or(Error::InvalidSpec)?;
        if !dns_label(name, 57) || !dns_label(uid, 63) {
            return Err(Error::InvalidSpec);
        }
        let spec = Spec::parse(&app["spec"])?;
        let owner = json!({"apiVersion":VERSION, "kind":"AraraApplication",
            "name":name, "uid":uid, "controller":true});
        let labels = json!({"app.kubernetes.io/name":"arara", "app.kubernetes.io/instance":name,
            "app.kubernetes.io/managed-by":"arara-operator", "arara.dev/application-uid":uid});
        let metadata =
            json!({"name":format!("arara-{name}"), "labels":labels, "ownerReferences":[owner]});
        let service = json!({"apiVersion":"v1", "kind":"Service", "metadata":metadata,
            "spec":{"type":"ClusterIP", "selector":labels, "ports":[
                {"name":"http","protocol":"TCP","port":3000,"targetPort":"http"}]}});
        let mut volumes = vec![json!({"name":"tmp","emptyDir":{"sizeLimit":"64Mi"}})];
        let mut mounts = vec![json!({"name":"tmp","mountPath":"/tmp"})];
        if let Some(secret) = spec.database_files_secret {
            volumes
                .push(json!({"name":"database","secret":{"secretName":secret,"defaultMode":288}}));
            mounts.push(json!({"name":"database","mountPath":"/etc/arara/db","readOnly":true}));
        }
        let flag = |enabled| if enabled { "1" } else { "0" };
        let env = [
            ("ARARA_AUDIT", flag(spec.audit)),
            ("ARARA_PORTAL", flag(spec.portal)),
            ("ARARA_GRAPHQL", flag(spec.graphql)),
            ("ARARA_EVENT_STORE", flag(spec.event_store)),
            ("ARARA_BIND", "0.0.0.0:3000"),
            ("ARARA_DEV_NO_AUTH", "0"),
            ("ARARA_ADMIN", "0"),
            ("ARARA_KEYCLOAK_ISSUER", &spec.keycloak.issuer),
            ("ARARA_KEYCLOAK_CLIENT_ID", &spec.keycloak.client_id),
            ("ARARA_KEYCLOAK_AUDIENCE", &spec.keycloak.audience),
        ]
        .map(|(key, value)| json!({"name":key,"value":value}));
        let probe = |path: &str, period: u32, timeout: u32, failures: u32| {
            json!({"httpGet":{"path":path,"port":"http","scheme":"HTTP"},
                "periodSeconds":period,"timeoutSeconds":timeout,"failureThreshold":failures})
        };
        let container = json!({
            "name":"api", "image":spec.image,"imagePullPolicy":"IfNotPresent",
            "command":["/usr/local/bin/api"], "args":["serve"],
            "securityContext":{"allowPrivilegeEscalation":false,"readOnlyRootFilesystem":true,
                "capabilities":{"drop":["ALL"]}},
            "ports":[{"containerPort":3000,"name":"http","protocol":"TCP"}],
            "envFrom":[{"secretRef":{"name":spec.runtime_secret}}],"env":env,"volumeMounts":mounts,
            "resources":{"requests":{"cpu":"100m","memory":"128Mi"},"limits":{"cpu":"1","memory":"512Mi"}},
            "startupProbe":probe("/health/live",2,2,60),
            "livenessProbe":probe("/health/live",10,2,3),
            "readinessProbe":probe("/health/ready",5,3,3)
        });
        let pod = json!({"containers":[container],"volumes":volumes,
            "serviceAccountName":"default", "automountServiceAccountToken":false,"enableServiceLinks":false,
            "terminationGracePeriodSeconds":60, "securityContext":{"runAsNonRoot":true,
                "runAsUser":10001,"runAsGroup":10001,"fsGroup":10001,"seccompProfile":{"type":"RuntimeDefault"}}});
        let deployment = json!({"apiVersion":"apps/v1","kind":"Deployment","metadata":metadata,
            "spec":{"replicas":spec.replicas,"minReadySeconds":5,"revisionHistoryLimit":3,
                "strategy":{"type":"RollingUpdate","rollingUpdate":{"maxUnavailable":0,"maxSurge":1}},
                "selector":{"matchLabels":labels},"template":{"metadata":{"labels":labels},"spec":pod}}});
        Ok(Self {
            service,
            deployment,
        })
    }
}

// Defaults como successThreshold e terminationMessagePath vêm do apiserver.
// Listas do operador são ordenadas e completas. Mapas aceitam defaults extras.
fn matches(current: &Value, wanted: &Value) -> bool {
    match (current, wanted) {
        (Value::Object(_), Value::Object(fields)) => {
            fields.iter().all(|(k, v)| matches(&current[k], v))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| matches(x, y))
        }
        _ => current == wanted,
    }
}

pub fn check_owner(current: &Value, wanted: &Value) -> Result<()> {
    if !matches(
        &current["metadata"]["ownerReferences"],
        &wanted["metadata"]["ownerReferences"],
    ) {
        return Err(Error::OwnershipConflict);
    }
    if !current["metadata"]["deletionTimestamp"].is_null() {
        return Err(Error::Deleting);
    }
    if wanted["kind"] == "Deployment" && current["spec"]["selector"] != wanted["spec"]["selector"] {
        return Err(Error::ImmutableSelector);
    }
    Ok(())
}

// JSON Patch com precondições evita escrever em um recurso trocado após o GET.
// Não substitua o spec inteiro do Service. O clusterIP pertence ao servidor.
pub fn patch(current: &Value, wanted: &Value) -> Vec<Value> {
    let mut ops = Vec::new();
    if wanted["kind"] == "Deployment" && current["spec"]["paused"] == true {
        ops.push(json!({"op":"add","path":"/spec/paused","value":false}));
    }
    if wanted["kind"] == "Service" && !current["spec"]["externalIPs"].is_null() {
        ops.push(json!({"op":"remove","path":"/spec/externalIPs"}));
    }
    let mut labels = current["metadata"]["labels"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    if !matches(
        &current["metadata"]["labels"],
        &wanted["metadata"]["labels"],
    ) {
        labels.extend(wanted["metadata"]["labels"].as_object().unwrap().clone());
        ops.push(json!({"op":"add","path":"/metadata/labels","value":labels}));
    }
    for (k, v) in wanted["spec"].as_object().unwrap() {
        let actual = &current["spec"][k];
        let pod = &actual["spec"];
        let unexpected_access = k == "template"
            && (["hostNetwork", "hostPID", "hostIPC"]
                .iter()
                .any(|&key| pod[key] == true)
                || pod["initContainers"]
                    .as_array()
                    .is_some_and(|xs| !xs.is_empty())
                || pod["containers"][0]["securityContext"]["privileged"] == true);
        if unexpected_access || !matches(actual, v) || (k == "selector" && actual != v) {
            let mut value = v.clone();
            if k == "template" {
                // Preserva anotações de rollout e rótulos adicionais do template.
                value["metadata"] = actual["metadata"].clone();
                let mut labels = actual["metadata"]["labels"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                labels.extend(v["metadata"]["labels"].as_object().unwrap().clone());
                value["metadata"]["labels"] = Value::Object(labels);
            }
            ops.push(json!({"op":"add","path":format!("/spec/{k}"),"value":value}));
        }
    }
    ops
}
