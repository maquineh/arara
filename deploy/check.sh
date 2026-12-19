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
settings:
  ARARA_ADMIN: "1"
  ARARA_DURABLE_BACKEND: kafka
  ARARA_DURABLE_GROUPS: "estoque,auditoria"
  ARARA_KAFKA_TLS: "1"
  ARARA_KAFKA_BROKERS: kafka.example.org:9093
  ARARA_SERVICES: estoque=https://estoque.example.org
  ARARA_GATEWAY_ROUTES: '[{"prefix":"/gateway/estoque","service":"estoque","methods":["GET"],"role":"estoque:read"}]'
autoscaling: {enabled: true}
grpc: {enabled: true, tlsSecret: grpc-tls}
ingress:
  enabled: true
  className: nginx
  host: loja.example.org
  paths: [/gateway, /produtos]
  tlsSecret: api-tls
networkPolicy:
  enabled: true
  allowedNamespaces: [ingress-nginx, operacoes]
OPTIONS

helm lint "$chart" --strict -f "$tmp/options.yml"
helm template loja "$chart" -f "$tmp/options.yml" >"$tmp/full.yaml"
helm template loja "$chart" -f "$tmp/options.yml" --set mode=migrate >"$tmp/ddl.yaml"
helm template loja "$chart" --set replicaCount=1,saga.existingClaim=diario,settings.ARARA_DURABLE_BACKEND=rabbitmq >"$tmp/saga.yaml"

for bad in mode=drop replicaCount=0 migrationSecret=loja-runtime grpc.enabled=true \
    ingress.enabled=true 'ingress.paths[0]=/admin' 'ingress.paths[0]=/' \
    networkPolicy.enabled=true autoscaling.minReplicas=7 saga.existingClaim=diario \
    replicaCount=1,saga.existingClaim=diario,autoscaling.enabled=true \
    settings.ARARA_KAFKA_PASSWORD=invalid settings.ARARA_SAGA_PATH=invalid; do
    if helm template loja "$chart" --set "$bad" > /dev/null 2>&1; then
        echo "Configuração inválida aceita pelo Helm: $bad" >&2
        exit 1
    fi
done

python3 - "$tmp" <<'PY'
from pathlib import Path
import sys
import yaml

tmp = Path(sys.argv[1])
def read(p):
    return list(yaml.safe_load_all(p))
def resources(name):
    return {r["kind"]: r for r in read((tmp / name).read_text())}
def pod(d):
    return d["spec"]["template"]["spec"]

if not __debug__:
    raise RuntimeError("Execute sem PYTHONOPTIMIZE")
for name in ["api.yaml", "plan.yaml", "migrate.yaml"]:
    assert read((Path("kubernetes") / name).read_text()) == read((tmp / name).read_text()), name
for name in ["plan.yaml", "migrate.yaml", "ddl.yaml"]:
    result = resources(name)
    assert list(result) == ["Job"]
    job = result["Job"]
    assert job["spec"]["suspend"] == (name != "plan.yaml")
    task = pod(job)["containers"][0]
    assert task["envFrom"] == [{"secretRef": {"name": "loja-ddl"}}]
    assert {entry["name"] for entry in task["env"]} <= {"ARARA_OUTBOX", "ARARA_TENANTS"}
    assert task["args"] == (["plan"] if name == "plan.yaml" else ["migrate"])
    assert "grpc-tls" not in str(job) and "loja-runtime" not in str(job)
full = resources("full.yaml")
assert set(full) == {"Deployment", "Service", "PodDisruptionBudget",
                     "HorizontalPodAutoscaler", "Ingress", "NetworkPolicy"}
deploy = full["Deployment"]
api = pod(deploy)["containers"][0]
assert "replicas" not in deploy["spec"] and "@sha256:" in api["image"]
assert full["Service"]["spec"]["selector"] == deploy["spec"]["selector"]["matchLabels"]
assert {p["port"] for p in full["Service"]["spec"]["ports"]} == {3000, 50051}
assert api["envFrom"] == [{"secretRef": {"name": "loja-runtime"}}]
assert {"ARARA_OUTBOX", "ARARA_GATEWAY_ROUTES", "ARARA_GRPC_CERT"} <= {e["name"] for e in api["env"]}
assert api["readinessProbe"]["httpGet"]["path"] == "/health/ready"
assert api["livenessProbe"]["httpGet"]["path"] == "/health/live"
single = resources("saga.yaml")
assert set(single) == {"Deployment", "Service"}
assert single["Deployment"]["spec"]["strategy"]["type"] == "Recreate"
assert "persistentVolumeClaim" in str(pod(single["Deployment"])["volumes"])
print("Manifests nativos, isolamento dos Jobs e opções de plataforma conferidos")
PY

kubeconform "${schema[@]}" kubernetes "$tmp"/*.yaml
