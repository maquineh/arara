"""GraphQL sobre os controllers da API gerada com o realm descartável de keycloak_e2e.py."""
from contextlib import closing
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import secrets
from select import select
from subprocess import PIPE, Popen, check_output
import sys

if not __debug__ or os.getenv("ARARA_CLI_E2E") != "1" or len(sys.argv) != 2:
    sys.exit("Use tests/keycloak_e2e.py com o executável da aplicação de teste")

binary = str(Path(sys.argv[1]).resolve(strict=True))
config = {key: value for key, value in os.environ.items() if not key.startswith("E2E_")}
multitenant = os.getenv("ARARA_TENANT_E2E") == "1"
for key in ("ARARA_RATE_LIMIT", "ARARA_RATE_WINDOW_SECONDS", "ARARA_TENANTS"):
    config.pop(key, None)
if multitenant:
    config["ARARA_TENANTS"] = "acme:loja_a,bravo:loja_b"
config.update(ARARA_BIND="127.0.0.1:0", ARARA_DEV_NO_AUTH="0", ARARA_GRAPHQL="1", ARARA_PORTAL="1",
              ARARA_REDIS_PREFIX="graphql-" + secrets.token_hex(12))
checks = 0


def call(path, body, status=200, identity="READER", tenant="acme", method="POST"):
    global checks
    headers = {"Content-Type": "application/json"}
    if multitenant and tenant:
        headers["X-Tenant-ID"] = tenant
    if identity:
        headers["Authorization"] = "Bearer " + os.environ[f"E2E_{identity}_TOKEN"]
    with closing(HTTPConnection("127.0.0.1", port, timeout=10)) as conn:
        conn.request(method, path, json.dumps(body).encode() if body else None, headers)
        res = conn.getresponse()
        assert res.status == status, (path, status, res.status)
        if path == "/graphql":
            assert res.getheader("Cache-Control") == "no-store"
        data = res.read()
        checks += 1
        if path == "/portal/schema.graphql":
            return data.decode()
        return json.loads(data) if data else None


with Popen([binary, "serve"], env=config, stdout=PIPE, text=True) as process:
    try:
        assert select([process.stdout], [], [], 30)[0], "A API não iniciou em 30 segundos"
        line = process.stdout.readline()
        assert line.startswith("Swagger UI em http://127.0.0.1:"), line
        port = int(line.split(":")[-1].split("/")[0])
        # O contrato publicado e a exportação offline têm os mesmos recursos e permissões.
        offline = {k: v for k, v in config.items()
                   if k in {"PATH", "ARARA_TENANTS", "ARARA_BIND", "ARARA_DEV_NO_AUTH"}}
        offline["ARARA_VAULT_PATH"] = "inacessivel"
        rest = json.loads(check_output([binary, "export", "openapi"], env=offline))
        graphql = check_output([binary, "export", "graphql"], env=offline).decode()
        for path in ("/portal/openapi.json", "/openapi.json"):
            assert rest == call(path, None, identity=None, method="GET")
        assert graphql == call("/portal/schema.graphql", None, identity=None, method="GET")
        product = {"nome": "Teste GraphQL", "preco": 250, "ativo": True}
        row = call("/produtos", product, 201, "WRITER")
        key = str(row["id"])
        request = {
            "query": "query Item($id:ID!){produto:produtosById(id:$id){id nome ativo preco}}",
            "operationName": "Item", "variables": {"id": key},
        }
        call("/graphql", request, 401, None)
        call("/graphql", request, 401, "WRONG_AUD")
        denied = call("/graphql", request, identity="NO_ROLE")
        assert denied["errors"][0]["extensions"]["status"] == 403
        result = call("/graphql", request)
        assert result["data"]["produto"] == dict(product, id=key, preco="250"), result
        page = call("/graphql", {"query": "{produtos(perPage:1){page perPage items{id}}}"})
        assert page["data"]["produtos"]["page"] == 1
        assert page["data"]["produtos"]["perPage"] == 1
        assert len(page["data"]["produtos"]["items"]) == 1
        mixed = call("/graphql", {"query": "{produtos{total} clientes{total}}"})
        assert mixed["errors"][0]["extensions"]["status"] == 403
        assert mixed["data"]["produtos"]["total"] == str(int(mixed["data"]["produtos"]["total"]))
        assert mixed["data"]["clientes"] is None
        if multitenant:
            for tenant, code in [(None, 400), ("bravo", 403)]:
                rejected = call("/graphql", request, tenant=tenant)
                assert rejected["errors"][0]["extensions"]["status"] == code
        assert call("/graphql", {"query": "mutation { produtos {total} }"})["errors"]
        assert call("/graphql", {"query": "{__schema{types{name}}}"})["errors"]
        call("/produtos/" + key, None, 204, "WRITER", method="DELETE")
        missing = call("/graphql", request)
        assert missing["errors"][0]["extensions"]["status"] == 404
        print(f"GraphQL, CRUD e Keycloak. {checks} verificações HTTP concluídas.")
    finally:
        process.terminate()
        process.wait(timeout=20)
