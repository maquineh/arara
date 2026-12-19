use super::*;
use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::net::TcpListener;

const APPS: &str = "/apis/arara.dev/v1alpha1/namespaces/test/araraapplications";
const DEP: &str = "/apis/apps/v1/namespaces/test/deployments/arara-loja";
const SVC: &str = "/api/v1/namespaces/test/services/arara-loja";

fn app() -> Value {
    json!({"apiVersion":VERSION, "kind":"AraraApplication",
        "metadata":{"name":"loja","namespace":"test","uid":"uid-1","resourceVersion":"10","generation":1},
        "spec":{"image":"registry.example.org/equipe/loja:1.0.0","runtimeSecret":"loja-runtime",
            "migrationSecret":"loja-ddl","databaseFilesSecret":"loja-cert","audit":true,"eventStore":true,"portal":true,"graphql":true,
            "keycloak":{"issuer":"https://id.example.org/realms/arara", "clientId":"loja","audience":"loja"}}})
}

#[derive(Default)]
struct Api {
    app: Value,
    objects: BTreeMap<String, Value>,
    writes: u32,
    get_fail: bool,
    race: bool,
}

type Shared = Arc<Mutex<Api>>;

async fn api(
    State(state): State<Shared>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<Value>) {
    let mut state = state.lock().unwrap();
    let path = uri.path();
    assert_eq!(headers["authorization"], "Bearer local-api-fixture");
    if method == Method::GET && path == APPS {
        // Primeira página vazia com cursor opaco contendo caracteres reservados.
        let page = match uri.query().unwrap() {
            "limit=100" => json!({"metadata":{"continue":"a+b="},"items":[]}),
            "limit=100&continue=a%2Bb%3D" => json!({"items":[state.app]}),
            q => panic!("query {q}"),
        };
        return (StatusCode::OK, Json(page));
    }
    let status_path = format!("{APPS}/loja/status");
    if method == Method::GET {
        assert!(matches!(path, DEP | SVC));
        if state.get_fail {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({"message":"NUNCA_COPIAR_A_RESPOSTA"})),
            );
        }
        return match state.objects.get(path) {
            None => (StatusCode::NOT_FOUND, Json(Value::Null)),
            Some(v) => (StatusCode::OK, Json(v.clone())),
        };
    }
    let data: Value = serde_json::from_slice(&body).unwrap();
    if method == Method::POST {
        let full = format!("{path}/arara-loja");
        assert!(matches!(full.as_str(), DEP | SVC));
        assert_eq!(data["metadata"]["name"], "arara-loja");
        let mut obj = data;
        obj["metadata"]["uid"] = json!("child");
        obj["metadata"]["resourceVersion"] = json!("1");
        if full == SVC {
            obj["spec"]["clusterIP"] = json!("10.0.0.1");
        } else {
            obj["metadata"]["generation"] = json!(1);
            obj["spec"]["template"]["spec"]["containers"][0]["readinessProbe"]["successThreshold"] =
                json!(1);
        }
        assert!(state.objects.insert(full, obj.clone()).is_none());
        state.writes += 1;
        return (StatusCode::CREATED, Json(obj));
    }
    assert_eq!(method, Method::PATCH);
    assert_eq!(headers["content-type"], "application/json-patch+json");
    if state.race && path == DEP {
        state.race = false;
        state.objects.get_mut(DEP).unwrap()["metadata"]["resourceVersion"] = json!("999");
    }
    let obj = if path == status_path {
        &mut state.app
    } else {
        state.objects.get_mut(path).unwrap()
    };
    let ops = data.as_array().unwrap();
    assert_eq!(ops[0]["path"], "/metadata/uid");
    assert_eq!(ops[1]["path"], "/metadata/resourceVersion");
    for op in &ops[..2] {
        assert_eq!(op["op"], "test");
        if obj.pointer(op["path"].as_str().unwrap()) != Some(&op["value"]) {
            return (StatusCode::CONFLICT, Json(Value::Null));
        }
    }
    assert!(ops.len() > 2);
    for op in &ops[2..] {
        assert_eq!(op["op"], "add");
        let (parent, key) = op["path"].as_str().unwrap().rsplit_once('/').unwrap();
        if path == status_path {
            assert_eq!(key, "status")
        }
        obj.pointer_mut(parent).unwrap()[key] = op["value"].clone();
    }
    if path == DEP {
        obj["metadata"]["generation"] = json!(obj["metadata"]["generation"].as_u64().unwrap() + 1);
    }
    obj["metadata"]["resourceVersion"] = json!(
        (obj["metadata"]["resourceVersion"]
            .as_str()
            .unwrap()
            .parse::<u32>()
            .unwrap()
            + 1)
        .to_string()
    );
    let result = obj.clone();
    state.writes += 1;
    (StatusCode::OK, Json(result))
}

async fn mock() -> (Shared, Cluster) {
    let state = Arc::new(Mutex::new(Api {
        app: app(),
        ..Api::default()
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().fallback(api).with_state(state.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (
        state,
        Cluster {
            client: Client::builder().no_proxy().build().unwrap(),
            server,
            namespace: "test".into(),
            token: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/token.txt"),
        },
    )
}

#[tokio::test]
async fn converge_scale_repair_and_recreate_service() {
    let (server, k) = mock().await;
    k.scan().await.unwrap();
    k.scan().await.unwrap();
    {
        let mut s = server.lock().unwrap();
        assert_eq!(s.writes, 3);
        assert_eq!(s.app["status"]["phase"], "Progressing");
        let dep = s.objects.get_mut(DEP).unwrap();
        let pod = &dep["spec"]["template"]["spec"];
        assert_eq!(pod["automountServiceAccountToken"], false);
        assert_eq!(pod["volumes"][1]["secret"]["secretName"], "loja-cert");
        let api = &pod["containers"][0];
        assert_eq!(api["args"], json!(["serve"]));
        assert_eq!(
            api["envFrom"],
            json!([{"secretRef":{"name":"loja-runtime"}}])
        );
        assert!(!dep.to_string().contains("loja-ddl"));
        for name in [
            "ARARA_AUDIT",
            "ARARA_EVENT_STORE",
            "ARARA_PORTAL",
            "ARARA_GRAPHQL",
        ] {
            assert!(
                api["env"]
                    .as_array()
                    .unwrap()
                    .contains(&json!({"name":name,"value":"1"}))
            );
        }
        dep["status"] = json!({"observedGeneration":1,"replicas":2,"availableReplicas":2,
            "updatedReplicas":2,"readyReplicas":2});
    }
    k.scan().await.unwrap();
    {
        let mut s = server.lock().unwrap();
        assert_eq!(s.app["status"]["phase"], "Ready");
        assert_eq!(s.app["status"]["conditions"][0]["status"], "True");
        let dep = s.objects.get_mut(DEP).unwrap();
        dep["spec"]["template"]["spec"]["containers"][0]["args"] = json!(["migrate"]);
        dep["spec"]["template"]["metadata"]["annotations"] = json!({"keep":"yes"});
        s.objects.get_mut(SVC).unwrap()["spec"]["selector"]["foreign"] = json!("label");
        s.app["metadata"]["generation"] = json!(2);
        s.app["spec"]["replicas"] = json!(3);
    }
    k.scan().await.unwrap();
    {
        let mut s = server.lock().unwrap();
        let template = &s.objects[DEP]["spec"]["template"];
        assert_eq!(template["spec"]["containers"][0]["args"], json!(["serve"]));
        assert_eq!(template["metadata"]["annotations"]["keep"], "yes");
        assert_eq!(s.objects[DEP]["spec"]["replicas"], 3);
        assert_eq!(s.objects[SVC]["spec"]["clusterIP"], "10.0.0.1");
        assert_eq!(
            s.objects[SVC]["spec"]["selector"],
            template["metadata"]["labels"]
        );
        assert_eq!(s.app["status"]["phase"], "Progressing");
        assert_eq!(s.app["status"]["observedGeneration"], 2);
        s.objects.remove(SVC);
    }
    k.scan().await.unwrap();
    assert!(server.lock().unwrap().objects.contains_key(SVC));
}

#[tokio::test]
async fn never_adopt_or_write_during_deletion() {
    let (server, k) = mock().await;
    {
        let mut state = server.lock().unwrap();
        let mut foreign = Desired::new(&app()).unwrap().service;
        foreign["metadata"]["ownerReferences"][0]["uid"] = json!("previous-uid");
        state.objects.insert(SVC.into(), foreign);
    }
    k.scan().await.unwrap();
    {
        let mut state = server.lock().unwrap();
        assert_eq!(state.app["status"]["reason"], "OwnershipConflict");
        assert_eq!(state.writes, 1);
        assert!(!state.objects.contains_key(DEP));
        state.objects.clear();
        state.app["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
    }
    k.scan().await.unwrap();
    assert_eq!(server.lock().unwrap().writes, 1);
}

#[tokio::test]
async fn redact_errors_and_retry_conflict_on_next_scan() {
    let (server, k) = mock().await;
    server.lock().unwrap().get_fail = true;
    k.scan().await.unwrap();
    {
        let mut s = server.lock().unwrap();
        assert_eq!(s.app["status"]["reason"], "ApiError403");
        assert!(!s.app.to_string().contains("NUNCA_COPIAR"));
        s.get_fail = false;
    }
    k.scan().await.unwrap();
    {
        let mut s = server.lock().unwrap();
        s.objects.get_mut(DEP).unwrap()["spec"]["replicas"] = json!(4);
        s.race = true;
    }
    k.scan().await.unwrap();
    {
        let s = server.lock().unwrap();
        assert_eq!(s.app["status"]["reason"], "ApiError409");
        assert_eq!(s.objects[DEP]["spec"]["replicas"], 4);
    }
    k.scan().await.unwrap();
    assert_eq!(server.lock().unwrap().objects[DEP]["spec"]["replicas"], 2);
}

#[test]
fn invalid_spec_is_rejected_before_rendering() {
    for (path, value) in [
        ("/spec/migrationSecret", "loja-runtime"),
        ("/spec/databaseFilesSecret", "loja-ddl"),
        (
            "/spec/keycloak/issuer",
            "https://user:pass@host.example.org/issuer",
        ),
        ("/spec/keycloak/clientId", "$(ARARA_AUDIT_KEY)"),
        ("/metadata/name", "../other"),
    ] {
        let mut input = app();
        *input.pointer_mut(path).unwrap() = json!(value);
        assert!(matches!(Desired::new(&input), Err(Error::InvalidSpec)));
    }
}

#[test]
fn stale_rollout_cannot_signal_ready_and_deadline_triggers_error() {
    let mut dep = Desired::new(&app()).unwrap().deployment;
    dep["metadata"]["generation"] = json!(2);
    dep["status"] = json!({"observedGeneration":1,"replicas":2,"availableReplicas":2,
        "updatedReplicas":2,"readyReplicas":2});
    assert_eq!(status(&app(), Ok(dep.clone()))["phase"], "Progressing");
    dep["status"]["observedGeneration"] = json!(2);
    dep["status"]["conditions"] =
        json!([{"type":"Progressing","status":"False","reason":"ProgressDeadlineExceeded"}]);
    assert_eq!(status(&app(), Ok(dep))["phase"], "Error");
}

#[test]
#[ignore = "requer kubeconform no PATH e KUBE_SCHEMA_DIR com schemas locais"]
fn validate_children() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let schema =
        std::env::var("KUBE_SCHEMA_DIR").unwrap() + "/{{.ResourceKind}}{{.KindSuffix}}.json";
    let desired = Desired::new(&app()).unwrap();
    for obj in [desired.deployment, desired.service] {
        let mut child = Command::new("kubeconform")
            .args(["-strict", "-summary", "-schema-location", &schema])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(obj.to_string().as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
}

#[test]
fn explicit_pause_and_external_ips_are_drift() {
    let desired = Desired::new(&app()).unwrap();
    let mut current = desired.deployment.clone();
    current["spec"]["paused"] = json!(true);
    current["spec"]["template"]["spec"]["hostNetwork"] = json!(true);
    let ops = patch(&current, &desired.deployment);
    assert!(
        ops.iter()
            .any(|op| op["path"] == "/spec/paused" && op["value"] == false)
    );
    assert!(
        ops.iter().any(
            |op| op["path"] == "/spec/template" && op["value"]["spec"]["hostNetwork"].is_null()
        )
    );
    let mut current = desired.service.clone();
    current["spec"]["externalIPs"] = json!(["192.0.2.10"]);
    assert_eq!(
        patch(&current, &desired.service),
        vec![json!({"op":"remove","path":"/spec/externalIPs"})]
    );
}
