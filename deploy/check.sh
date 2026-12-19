#!/usr/bin/env bash
# Verificação local. Não acessa a API de um cluster.
set -euo pipefail
cd "$(dirname "$0")"
chart=helm/arara
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
schema=(-strict -summary -kubernetes-version "${KUBE_VERSION:-1.32.0}")
if [[ -n "${KUBE_SCHEMA_LOCATION:-}" ]]; then
    schema+=(-schema-location "$KUBE_SCHEMA_LOCATION")
fi

for mode in api plan migrate; do
    helm lint "$chart" --strict --set "mode=$mode"
    helm template loja "$chart" --set "mode=$mode" >"$tmp/$mode.yaml"
done

cat > "$tmp/options.yml" <<'OPTIONS'
image:
  pullSecret: registry
  digest: sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
databaseFilesSecret: db-files
tenants: acme:loja_a,bravo:loja_b
outbox: {enabled: true}
eventStore: {enabled: true}
audit: {enabled: true}
saga: {sql: true, schema: saga_shared}
mesh:
  enabled: true
  serviceAccount: estoque-api
  allowedPrincipals: ["cluster.local/ns/comercio/sa/checkout", "cluster.local/ns/operacoes/sa/observador", "cluster.local/ns/ingress-nginx/sa/ingress-nginx"]
discovery: {tlsSecret: discovery-tls}
settings:
  ARARA_ADMIN: "1"
  ARARA_ADMIN_CLUSTER: "1"
  ARARA_ADMIN_CLUSTER_PREFIX: loja-dev
  ARARA_GRAPHQL: "1"
  ARARA_PORTAL: "1"
  ARARA_FLAGS: '{"estoque":true}'
  ARARA_RESILIENCE: '{"estoque":{"attempts":2,"max_concurrent":32}}'
  ARARA_DURABLE_BACKEND: kafka
  ARARA_DURABLE_GROUPS: "estoque,auditoria"
  ARARA_KAFKA_TLS: "1"
  ARARA_KAFKA_BROKERS: kafka.example.org:9093
  ARARA_SERVICES: estoque=https://estoque.example.org
  ARARA_GATEWAY_ROUTES: '[{"prefix":"/gateway/estoque","service":"estoque","methods":["GET"],"role":"estoque:read"}]'
autoscaling: {enabled: true}
grpc: {enabled: true, tlsSecret: grpc-tls, clientCaSecret: client-ca}
ingress:
  enabled: true
  className: nginx
  host: loja.example.org
  paths: [/gateway, /produtos]
  tlsSecret: api-tls
networkPolicy:
  enabled: true
  allowedNamespaces: [ingress-nginx, comercio, operacoes]
OPTIONS

helm lint "$chart" --strict -f "$tmp/options.yml"
helm template loja "$chart" -f "$tmp/options.yml" >"$tmp/full.yml"
helm template loja "$chart" -f "$tmp/options.yml" --set mode=migrate >"$tmp/ddl.yaml"
helm template loja "$chart" --set replicaCount=1,saga.existingClaim=diario,settings.ARARA_DURABLE_BACKEND=rabbitmq >"$tmp/saga.yaml"

helm template loja "$chart" -f "$tmp/options.yml" --set mode=plan >"$tmp/preview.yaml"
helm template loja "$chart" -f "$tmp/options.yml" --set grpc.enabled=false,grpc.clientCaSecret="",grpc.tlsSecret="" >"$tmp/mesh-http.yml"

if [[ -n "${ISTIOCTL:-}" ]]; then
    for profile in full mesh-http; do
        "$ISTIOCTL" validate -f "$tmp/$profile.yml"
        "$ISTIOCTL" analyze --use-kube=false --failure-threshold Error "$tmp/$profile.yml"
    done
fi

for bad in mode=drop replicaCount=0 migrationSecret=loja-runtime grpc.enabled=true \
    ingress.enabled=true 'ingress.paths[0]=/admin' 'ingress.paths[0]=/' \
    networkPolicy.enabled=true autoscaling.minReplicas=7 saga.existingClaim=diario \
    replicaCount=1,saga.existingClaim=diario,autoscaling.enabled=true \
    settings.ARARA_PORTAL=invalid audit.enabled=invalid settings.ARARA_AUDIT_KEY=invalid \
    settings.ARARA_KAFKA_PASSWORD=invalid settings.ARARA_SAGA_PATH=invalid \
    saga.schema=demo replicaCount=1,saga.sql=true,saga.existingClaim=diario \
    grpc.clientCaSecret=clients settings.ARARA_MTLS_KEY=invalid \
    mesh.enabled=true mesh.enabled=true,mesh.serviceAccount=loja \
    'mesh.enabled=true,mesh.allowedPrincipals[0]=cluster.local/ns/comercio/sa/checkout' \
    'mesh.enabled=true,mesh.serviceAccount=loja,mesh.allowedPrincipals[0]=*' \
    'mesh.enabled=true,mesh.serviceAccount=loja,mesh.allowedPrincipals[0]=cluster.local/ns/a/sa/*'; do
    if helm template loja "$chart" --set "$bad" > /dev/null 2>&1; then
        echo "Configuração inválida aceita pelo Helm: $bad" >&2
        exit 1
    fi
done
if helm template loja "$chart" --set-string settings.ARARA_ADMIN_CLUSTER=1 > /dev/null 2>&1; then
    echo "Cluster sem painel aceito pelo Helm" >&2
    exit 1
fi

python3 - "$tmp" <<'PY'
from pathlib import Path
import os
import sys
import yaml

tmp = Path(sys.argv[1])
def read(p):
    return list(yaml.safe_load_all(p))
def resources(name):
    docs = read((tmp / name).read_text())
    indexed = {r["kind"]: r for r in docs}
    assert len(indexed) == len(docs)
    return indexed
def pod(d):
    return d["spec"]["template"]["spec"]

if not __debug__:
    raise RuntimeError("Execute sem PYTHONOPTIMIZE")
for name in ["api.yaml", "plan.yaml", "migrate.yaml"]:
    assert read((Path("kubernetes") / name).read_text()) == read((tmp / name).read_text()), name
default = pod(resources("api.yaml")["Deployment"])["containers"][0]
default_env = {item["name"]: item["value"] for item in default["env"]}
assert default_env["ARARA_AUDIT"] == default_env["ARARA_PORTAL"] == "0"
for name in ["plan.yaml", "migrate.yaml", "preview.yaml", "ddl.yaml"]:
    result = resources(name)
    assert list(result) == ["Job"]
    job = result["Job"]
    migrate = name in {"migrate.yaml", "ddl.yaml"}
    enhanced = name in {"preview.yaml", "ddl.yaml"}
    assert job["spec"]["suspend"] == migrate
    task = pod(job)["containers"][0]
    assert task["envFrom"] == [{"secretRef": {"name": "loja-ddl"}}]
    params = {item["name"]: item["value"] for item in task["env"]}
    expected = dict.fromkeys(["ARARA_AUDIT", "ARARA_OUTBOX", "ARARA_EVENT_STORE", "ARARA_SAGA_SQL"], "1" if enhanced else "0")
    if enhanced:
        expected.update(ARARA_TENANTS="acme:loja_a,bravo:loja_b", ARARA_SAGA_SCHEMA="saga_shared")
        assert job["spec"]["template"]["metadata"]["labels"]["sidecar.istio.io/inject"] == "false"
    assert params == expected
    assert task["args"] == (["migrate"] if migrate else ["plan"])
    assert not {"serviceAccountName", "initContainers"}.intersection(pod(job))
    for secret in ["grpc-tls", "client-ca", "discovery-tls", "loja-runtime"]:
        assert secret not in str(job)

def check_mesh(profile, ports):
    docs = resources(profile + ".yml")
    access = docs.pop("AuthorizationPolicy")
    peers = docs.pop("PeerAuthentication")
    deploy = docs["Deployment"]
    labels = deploy["spec"]["selector"]["matchLabels"]
    assert access["apiVersion"] == peers["apiVersion"] == "security.istio.io/v1"
    assert peers["spec"] == {"selector":{"matchLabels":labels}, "mtls":{"mode":"STRICT"}}
    assert access["spec"]["selector"]["matchLabels"] == labels
    assert access["spec"]["action"] == "ALLOW"
    principals = ["cluster.local/ns/comercio/sa/checkout", "cluster.local/ns/operacoes/sa/observador", "cluster.local/ns/ingress-nginx/sa/ingress-nginx"]
    assert access["spec"]["rules"] == [{
        "from": [{"source": {"principals": principals}}],
        "to": [{"operation": {"ports": ports}}]
    }]
    metadata = deploy["spec"]["template"]["metadata"]
    assert metadata["labels"]["sidecar.istio.io/inject"] == "true"
    assert metadata["annotations"]["sidecar.istio.io/rewriteAppHTTPProbers"] == "true"
    spec = pod(deploy)
    assert spec["serviceAccountName"] == "estoque-api" and not spec["automountServiceAccountToken"]
    guard = spec["initContainers"][0]
    assert "sidecar.istio.io/status" in guard["env"][0]["valueFrom"]["fieldRef"]["fieldPath"]
    assert "envFrom" not in guard and guard["securityContext"]["readOnlyRootFilesystem"]
    assert {str(p["port"]) for p in docs["Service"]["spec"]["ports"]} == set(ports)
    if "50051" not in ports:
        assert "ARARA_GRPC_" not in str(docs)
    # Kubeconform valida só os tipos nativos. Os CRDs são conferidos abaixo.
    (tmp / (profile + ".yaml")).write_text(yaml.safe_dump_all(docs.values()))
    return docs, [peers,access]
full, full_policies = check_mesh("full", ["3000", "50051"])
_, http_policies = check_mesh("mesh-http", ["3000"])
if os.getenv("ISTIO_CRD_FILE"):
    from jsonschema import Draft4Validator
    apis = {}
    for crd in read(Path(os.environ["ISTIO_CRD_FILE"]).read_text()):
        if not crd or crd.get("kind") != "CustomResourceDefinition":
            continue
        spec = crd["spec"]
        if spec["group"] == "security.istio.io":
            for v in spec["versions"]:
                if v["name"] == "v1" and v["served"]:
                    apis[spec["names"]["kind"]] = v["schema"]["openAPIV3Schema"]
    for obj in full_policies + http_policies:
        Draft4Validator(apis[obj["kind"]]).validate(obj)
    print("Quatro políticas conferidas com os schemas OpenAPI v1 dos CRDs Istio")
assert set(full) == {"Deployment", "Service", "PodDisruptionBudget",
                     "HorizontalPodAutoscaler", "Ingress", "NetworkPolicy"}
deploy = full["Deployment"]
api = pod(deploy)["containers"][0]
assert "replicas" not in deploy["spec"] and "@sha256:" in api["image"]
assert full["Service"]["spec"]["selector"] == deploy["spec"]["selector"]["matchLabels"]
assert {p["port"] for p in full["Service"]["spec"]["ports"]} == {3000, 50051}
assert api["envFrom"] == [{"secretRef": {"name": "loja-runtime"}}]
env = {entry["name"]: entry for entry in api["env"]}
assert len(env) == len(api["env"])
assert env["ARARA_INSTANCE_ID"]["valueFrom"]["fieldRef"]["fieldPath"] == "metadata.name"
for key in ["ARARA_AUDIT","ARARA_PORTAL","ARARA_ADMIN_CLUSTER","ARARA_EVENT_STORE","ARARA_OUTBOX","ARARA_SAGA_SQL","ARARA_GRAPHQL"]:
    assert env[key]["value"] == "1"
assert env["ARARA_SAGA_SCHEMA"]["value"] == "saga_shared" and "ARARA_SAGA_PATH" not in env
assert {"ARARA_FLAGS", "ARARA_RESILIENCE", "ARARA_GATEWAY_ROUTES", "ARARA_ADMIN_CLUSTER_PREFIX"} <= set(env)
assert full["Service"]["spec"]["ports"][1]["appProtocol"] == "tcp"
mounts = {m["mountPath"]:m["name"] for m in api["volumeMounts"] if m.get("readOnly")}
secrets = {v["name"]:v["secret"]["secretName"] for v in pod(deploy)["volumes"] if "secret" in v}
for key, expected, filename in [
    ("ARARA_GRPC_CERT","grpc-tls","tls.crt"),
    ("ARARA_GRPC_KEY","grpc-tls","tls.key"),
    ("ARARA_GRPC_CLIENT_CA","client-ca","ca.crt"),
    ("ARARA_MTLS_CA","discovery-tls","ca.crt"),
    ("ARARA_MTLS_CERT","discovery-tls","tls.crt"),
    ("ARARA_MTLS_KEY","discovery-tls","tls.key"),
]:
    p = Path(env[key]["value"])
    assert p.name == filename and secrets[mounts[str(p.parent)]] == expected
assert api["readinessProbe"]["httpGet"]["path"] == "/health/ready"
assert api["livenessProbe"]["httpGet"]["path"] == "/health/live"
single = resources("saga.yaml")
assert set(single) == {"Deployment", "Service"}
assert single["Deployment"]["spec"]["strategy"]["type"] == "Recreate"
assert "persistentVolumeClaim" in str(pod(single["Deployment"])["volumes"])
print("Manifestos nativos, isolamento dos Jobs, Istio, mTLS e opções de plataforma conferidos")
PY

kubeconform "${schema[@]}" kubernetes "$tmp"/*.yaml
