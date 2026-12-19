//! Operador por namespace. O ciclo relê o estado observado, inclusive em
//! reinícios, sem cache persistente nem finalizers que bloqueiem a remoção.
mod resources;
#[cfg(test)]
mod tests;

use chrono::{SecondsFormat, Utc};
use reqwest::{Certificate, Client, RequestBuilder, redirect::Policy};
use resources::{Desired, VERSION, check_owner, dns_label, patch};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::fs;

#[derive(Debug)]
enum Error {
    InvalidSpec,
    OwnershipConflict,
    ImmutableSelector,
    Deleting,
    InvalidResponse,
    ServiceAccount,
    Unreachable,
    Api(u16),
}
type Result<T> = std::result::Result<T, Error>;

struct Cluster {
    client: Client,
    server: String,
    namespace: String,
    token: PathBuf,
}

impl Cluster {
    async fn in_cluster() -> Result<Self> {
        let dir = Path::new("/var/run/secrets/kubernetes.io/serviceaccount");
        let namespace = fs::read_to_string(dir.join("namespace"))
            .await
            .map_err(|_| Error::ServiceAccount)?;
        let namespace = namespace.trim().to_owned();
        if !dns_label(&namespace, 63) {
            return Err(Error::ServiceAccount);
        }
        let ca = fs::read(dir.join("ca.crt"))
            .await
            .map_err(|_| Error::ServiceAccount)?;
        let roots = Certificate::from_pem_bundle(&ca).map_err(|_| Error::ServiceAccount)?;
        if roots.is_empty() {
            return Err(Error::ServiceAccount);
        }
        let mut client = Client::builder()
            .no_proxy()
            .https_only(true)
            .redirect(Policy::none())
            .timeout(Duration::from_secs(10))
            .tls_built_in_root_certs(false);
        for certificate in roots {
            client = client.add_root_certificate(certificate);
        }
        Ok(Self {
            client: client.build().map_err(|_| Error::ServiceAccount)?,
            server: "https://kubernetes.default.svc".into(),
            namespace,
            token: dir.join("token"),
        })
    }

    // O token projetado pode ser rotacionado. O corpo de erros da API pode
    // incluir dados do objeto. Apenas o código HTTP vai para logs e status.
    async fn request(&self, request: RequestBuilder) -> Result<Value> {
        let token = fs::read_to_string(&self.token)
            .await
            .map_err(|_| Error::ServiceAccount)?;
        let response = request
            .bearer_auth(token.trim())
            .send()
            .await
            .map_err(|_| Error::Unreachable)?;
        if !response.status().is_success() {
            return Err(Error::Api(response.status().as_u16()));
        }
        response.json().await.map_err(|_| Error::InvalidResponse)
    }

    async fn update(&self, url: &str, current: &Value, changes: Vec<Value>) -> Result<Value> {
        let mut ops = Vec::new();
        for key in ["uid", "resourceVersion"] {
            let value = current["metadata"][key]
                .as_str()
                .ok_or(Error::InvalidResponse)?;
            ops.push(json!({"op":"test","path":format!("/metadata/{key}"),"value":value}));
        }
        ops.extend(changes);
        self.request(
            self.client
                .patch(url)
                .header("content-type", "application/json-patch+json")
                .json(&ops),
        )
        .await
    }

    async fn inspect(&self, endpoint: &str, wanted: &Value) -> Result<Option<Value>> {
        let name = wanted["metadata"]["name"]
            .as_str()
            .ok_or(Error::InvalidSpec)?;
        match self
            .request(self.client.get(format!("{endpoint}/{name}")))
            .await
        {
            Err(Error::Api(404)) => Ok(None),
            Err(e) => Err(e),
            Ok(current) => {
                check_owner(&current, wanted)?;
                Ok(Some(current))
            }
        }
    }

    async fn apply(&self, endpoint: &str, current: Option<Value>, wanted: &Value) -> Result<Value> {
        let Some(current) = current else {
            return self.request(self.client.post(endpoint).json(wanted)).await;
        };
        let changes = patch(&current, wanted);
        if changes.is_empty() {
            return Ok(current);
        }
        let name = wanted["metadata"]["name"]
            .as_str()
            .ok_or(Error::InvalidSpec)?;
        self.update(&format!("{endpoint}/{name}"), &current, changes)
            .await
    }

    async fn reconcile(&self, app: &Value) -> Result<Value> {
        let desired = Desired::new(app)?;
        let ns = &self.namespace;
        let deployments = format!("{}/apis/apps/v1/namespaces/{ns}/deployments", self.server);
        let services = format!("{}/api/v1/namespaces/{ns}/services", self.server);
        // Verifique ambos antes de gravar para evitar uma instalação parcial
        // quando já existe um recurso do Helm ou de outro controlador.
        let dep = self.inspect(&deployments, &desired.deployment).await?;
        let svc = self.inspect(&services, &desired.service).await?;
        let dep = self.apply(&deployments, dep, &desired.deployment).await?;
        self.apply(&services, svc, &desired.service).await?;
        Ok(dep)
    }

    async fn handle(&self, endpoint: &str, app: &Value) -> Result<()> {
        let meta = &app["metadata"];
        if !meta["deletionTimestamp"].is_null() {
            return Ok(());
        }
        let name = meta["name"].as_str().ok_or(Error::InvalidResponse)?;
        if meta["namespace"] != self.namespace
            || name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
            || matches!(name, "." | "..")
        {
            return Err(Error::InvalidResponse);
        }
        let state = status(app, self.reconcile(app).await);
        if state != app["status"] {
            self.update(
                &format!("{endpoint}/{name}/status"),
                app,
                vec![json!({"op":"add","path":"/status","value":state})],
            )
            .await?;
            eprintln!("{name} {} {}", state["phase"], state["reason"]);
        }
        Ok(())
    }

    async fn scan(&self) -> Result<()> {
        let apps = format!(
            "{}/apis/{VERSION}/namespaces/{}/araraapplications",
            self.server, self.namespace
        );
        let mut cursor = String::new();
        loop {
            let mut request = self.client.get(&apps).query(&[("limit", "100")]);
            if !cursor.is_empty() {
                request = request.query(&[("continue", &cursor)]);
            }
            let page = self.request(request).await?;
            for app in page["items"].as_array().ok_or(Error::InvalidResponse)? {
                if let Err(e) = self.handle(&apps, app).await {
                    eprintln!("Falha ao processar aplicação ou registrar status. {e:?}");
                }
            }
            let Some(next) = page["metadata"]["continue"]
                .as_str()
                .filter(|s| !s.is_empty())
            else {
                return Ok(());
            };
            if cursor == next {
                return Err(Error::InvalidResponse);
            }
            cursor = next.to_owned();
        }
    }
}

fn status(app: &Value, result: Result<Value>) -> Value {
    let mut ready = 0;
    let (phase, reason) = match result {
        Err(Error::Api(code)) => ("Error", format!("ApiError{code}")),
        Err(e) => ("Error", format!("{e:?}")),
        Ok(dep) => {
            let observed = &dep["status"];
            let desired = dep["spec"]["replicas"].as_u64().unwrap_or(0);
            ready = observed["readyReplicas"].as_u64().unwrap_or(0);
            let current = dep["metadata"]["generation"].as_u64().is_some_and(|g| {
                observed["observedGeneration"]
                    .as_u64()
                    .is_some_and(|v| v >= g)
            });
            let failed = observed["conditions"].as_array().is_some_and(|conditions| {
                conditions.iter().any(|c| {
                    c["type"] == "Progressing"
                        && c["status"] == "False"
                        && c["reason"] == "ProgressDeadlineExceeded"
                })
            });
            if current && failed {
                ("Error", "ProgressDeadlineExceeded".into())
            } else if current
                && desired > 0
                && ready == desired
                && ["availableReplicas", "updatedReplicas", "replicas"]
                    .iter()
                    .all(|&f| observed[f] == desired)
            {
                ("Ready", "Available".into())
            } else {
                ("Progressing", "WaitingForDeployment".into())
            }
        }
    };
    let generation = &app["metadata"]["generation"];
    let old = &app["status"]["conditions"][0];
    let condition = if phase == "Ready" { "True" } else { "False" };
    let transition = if old["status"] == condition && old["lastTransitionTime"].is_string() {
        old["lastTransitionTime"].clone()
    } else {
        json!(Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true))
    };
    json!({"observedGeneration":generation,"phase":phase,"reason":reason,"readyReplicas":ready,
        "conditions":[{"type":"Ready","status":condition,"reason":reason,
            "observedGeneration":generation,"lastTransitionTime":transition}]})
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let cluster = Cluster::in_cluster().await?;
    eprintln!("Arara Operator no namespace {}", cluster.namespace);
    let mut delay = 10;
    loop {
        match cluster.scan().await {
            Ok(()) => delay = 10,
            Err(error) => {
                eprintln!("Falha ao listar aplicações. {error:?}");
                delay = (delay * 2).min(120);
            }
        }
        tokio::time::sleep(Duration::from_secs(delay)).await;
    }
}
