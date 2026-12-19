"""Proxy e API de destino reais sob o mesmo realm descartável de tests/keycloak_e2e.py."""
from contextlib import closing, contextmanager
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys

if not __debug__ or os.getenv("ARARA_CLI_E2E") != "1" or len(sys.argv) != 2:
    sys.exit("Use tests/keycloak_e2e.py com o binário gerado com a feature gateway")

binary = str(Path(sys.argv[1]).resolve(strict=True))
config = {key: value for key, value in os.environ.items() if not key.startswith("E2E_")}
config.pop("ARARA_GATEWAY_ROUTES", None)
config.update(ARARA_BIND="127.0.0.1:0", ARARA_DEV_NO_AUTH="0", ARARA_ADMIN="0",
              ARARA_REDIS_PREFIX="gw-" + secrets.token_hex(12))


@contextmanager
def server(env):
    with subprocess.Popen([binary, "serve"], env=env, stdout=subprocess.PIPE, text=True) as proc:
        try:
            line = proc.stdout.readline().strip()
            assert line.startswith("Swagger UI em http://127.0.0.1:"), line
            yield int(line.split(":")[-1].split("/")[0])
        finally:
            proc.terminate()
            proc.wait(timeout=12)


checks = 0


def call(method, path, expected, user=None, payload=None, tenant=None):
    global checks
    headers = {"Content-Type": "application/json"}
    if user:
        headers["Authorization"] = "Bearer " + os.environ[f"E2E_{user}_TOKEN"]
    if tenant:
        headers["X-Tenant-ID"] = tenant
    body = json.dumps(payload).encode() if payload else None
    with closing(HTTPConnection("127.0.0.1", front, timeout=10)) as conn:
        conn.request(method, path, body, headers)
        res = conn.getresponse()
        assert res.status == expected, (method, path, expected, res.status)
        assert res.getheader("Cache-Control") == "no-store"
        data = res.read()
        checks += 1
        return json.loads(data) if data else None


read = "/gateway/consultar"
write = "/gateway/editar"
rule = dict(prefix=read, service="estoque", methods=["GET"], role="produtos:read",
            forward_bearer=True, upstream_path="/produtos")
rules = [
    rule,
    dict(rule, prefix=write, methods=["POST", "PUT", "DELETE"], role="produtos:write"),
    dict(rule, prefix="/gateway/retido", forward_bearer=False),
    dict(rule, prefix="/gateway/unidade", tenant=True),
    dict(rule, prefix="/gateway/piloto", flag="v2"),
    dict(rule, prefix="/gateway/futuro", flag="futuro", tenant=True),
]
with server(config) as dest:
    params = dict(config, ARARA_ADMIN="1", ARARA_GATEWAY_ROUTES=json.dumps(rules),
                  ARARA_FLAGS='{"v2":true,"futuro":{"enabled":true,"tenants":["bravo"]}}',
                  ARARA_RESILIENCE='{"estoque":{"max_concurrent":8,"attempts":2}}',
                  ARARA_SERVICES=f"estoque=http://127.0.0.1:{dest}")
    with server(params) as front:
        call("GET", read, 401)
        call("GET", read, 401, "WRONG_AUD")
        call("GET", read, 403, "NO_ROLE")
        call("POST", read, 405, "WRITER")
        call("POST", write, 403, "READER")
        call("GET", "/gateway/retido", 401, "READER")
        call("GET", "/gateway/unidade", 400, "READER")
        call("GET", "/gateway/unidade", 403, "READER", tenant="bravo")
        call("GET", "/gateway/piloto", 200, "READER")
        call("GET", "/gateway/futuro", 403, "READER", tenant="bravo")
        call("GET", "/gateway/futuro", 404, "READER", tenant="acme")
        record = {"nome": "Café", "preco": 1200, "ativo": True}
        saved = call("POST", write, 201, "WRITER", record)
        suffix = "/" + str(saved["id"])
        assert call("GET", read + suffix, 200, "READER") == saved
        assert call("GET", read + "?per_page=1", 200, "READER")["per_page"] == 1
        record["preco"] = 1400
        assert call("PUT", write + suffix, 200, "WRITER", record)["preco"] == 1400
        call("DELETE", write + suffix, 204, "WRITER")
        call("GET", read + suffix, 404, "READER")
        overview = call("GET", "/admin/api/overview", 200, "OBSERVER")
        stats = {r["prefix"]: r for r in overview["integrations"]["gateway"]}
        assert stats[read]["requests"] == 7 and stats[read]["denied"] == 3
        assert stats[write]["requests"] == 4 and stats[write]["denied"] == 1
        assert all(r["protected"] and r["errors"] == 0 for r in stats.values())
        assert "127.0.0.1" not in json.dumps(stats)
print(f"API Gateway, Keycloak, CRUD e Admin. {checks} verificações HTTP concluídas.")
