"""Contrato HTTP da aplicação gerada. Use apenas em um banco de teste vazio.

O roteiro em docs/testes-api.md explica o projeto e as variáveis necessárias.
O script cria as tabelas do projeto e usa somente a interface pública da API.
"""
from contextlib import contextmanager
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import secrets
from subprocess import Popen, run
import sys
import time

if not __debug__ or os.getenv("ARARA_CLI_E2E") != "1" or len(sys.argv) != 2:
    sys.exit("Use ARARA_CLI_E2E=1 python3 tests/cli_e2e.py CAMINHO_DO_BINARIO")
binary = str(Path(sys.argv[1]).resolve(strict=True))
reader, writer, unprivileged, other = [
    os.environ[f"E2E_{role}_TOKEN"] for role in ("READER", "WRITER", "NO_ROLE", "WRONG_AUD")
]
assert os.environ["ARARA_REDIS_URL"]
config = {k: v for k, v in os.environ.items() if not k.startswith("E2E_")}
config.update(ARARA_BIND="127.0.0.1:0", ARARA_DEV_NO_AUTH="0",
              ARARA_REDIS_PREFIX="test-" + secrets.token_hex(12),
              ARARA_REDIS_TTL_SECONDS="60")


def command(*args, env=config, success=True):
    p = run([binary, *args], env=env, capture_output=True, text=True, timeout=30)
    assert (p.returncode == 0) == success, (args, p.returncode)
    return p.stdout if success else p.stderr


@contextmanager
def server(env):
    with Popen([binary, "serve"], env=env, stdout=-1, text=True) as proc:
        try:
            line = proc.stdout.readline().strip()
            assert line.startswith("Swagger UI em http://127.0.0.1:"), line
            yield int(line.split(":")[-1].split("/")[0])
        finally:
            proc.terminate()
            proc.wait(timeout=10)


requests = 0


def call(method, path, status, token=None, body=None, cache=None, mime="application/json"):
    global requests
    headers = {"Content-Type": mime}
    if token:
        headers["Authorization"] = "Bearer " + token
    if body is not None and not isinstance(body, bytes):
        body = json.dumps(body).encode()
    conn = HTTPConnection("127.0.0.1", port, timeout=10)
    try:
        conn.request(method, path, body, headers)
        res = conn.getresponse()
        data = res.read()
        assert res.status == status, (method, path, status, res.status)
        if status == 401:
            assert res.getheader("WWW-Authenticate") == "Bearer"
        if cache or status in (401, 403, 404, 422):
            assert res.getheader("X-Arara-Cache") == cache, (path, cache)
        if cache:
            assert "no-store" in res.getheader("Cache-Control", "")
        requests += 1
        if data and res.getheader("Content-Type", "").startswith("application/json"):
            return json.loads(data)
        return data
    finally:
        conn.close()


assert "CREATE TABLE produtos" in command("plan")
assert "migration pendente" in command("serve", success=False)
assert "CREATE TABLE produtos" in command("migrate")
assert "Nenhuma alteração" in command("migrate")
assert "ARARA_KEYCLOAK_ISSUER" in command("serve", success=False, env={
    k: v for k, v in config.items() if k != "ARARA_KEYCLOAK_ISSUER"
})
assert "loopback" in command("serve", success=False, env=dict(
    config, ARARA_BIND="0.0.0.0:0", ARARA_DEV_NO_AUTH="1"
))
print("DDL explícito, migração idempotente e proteção padrão verificados.")

route = "/produtos"
dto = {"nome": "Açaí", "preco": 1290, "ativo": True}
with server(config) as port:
    assert b"swagger-ui" in call("GET", "/docs", 200)
    for asset in ["swagger-ui-bundle.js", "swagger-ui.css", "init.js"]:
        assert call("GET", "/docs/" + asset, 200)
    doc = call("GET", "/openapi.json", 200)
    assert doc["paths"][route]["post"]["x-keycloak-role"] == "produtos:write"
    assert doc["paths"][route + "/{id}"]["delete"]["security"] == [{"bearerAuth": []}]
    props = doc["components"]["schemas"]["Produto.Input"]["properties"]
    assert "id" not in props and props["nome"]["maxLength"] == 120 and props["preco"]["minimum"] == 0
    call("GET", route, 401)
    call("GET", route, 401, other)
    call("GET", route, 403, unprivileged)
    call("GET", "/clientes", 403, writer)
    call("POST", route, 403, reader, b"{")
    call("HEAD", route, 403, unprivileged)
    call("GET", route + "?page=0", 422, reader)
    call("GET", route + "?per_page=101", 422, reader)
    call("GET", route + "?order=nome", 400, reader)
    call("GET", route + "/-1", 422, reader)
    call("GET", route + "/abc", 422, reader)
    call("POST", route, 400, writer, b"{")
    call("POST", route, 415, writer, dto, mime="text/plain")
    call("POST", route, 422, writer, dict(dto, id=99))
    call("POST", route, 422, writer, dict(dto, preco="0"))
    call("POST", route, 422, writer, dict(dto, nome="a"*121))
    errors = call("POST", route, 422, writer, dict(dto, nome=" ", preco=-1))
    assert set(errors["campos"]) == {"nome", "preco"}
    assert not call("GET", route, 200, reader, cache="MISS")["items"]
    assert not call("GET", route, 200, reader, cache="HIT")["items"]
    saved = call("POST", route, 201, writer, dto)
    assert saved["id"] > 0 and saved == dict(dto, id=saved["id"])
    item = f'{route}/{saved["id"]}'
    page = call("GET", route, 200, reader, cache="MISS")
    assert page == dict(items=[saved], page=1, per_page=20, total=1, total_pages=1)
    assert call("GET", route + "?page=1&per_page=20", 200, reader, cache="HIT") == page
    assert not call("GET", route + "?page=2", 200, reader, cache="MISS")["items"]
    assert call("GET", item, 200, reader, cache="MISS") == saved
    assert call("GET", item, 200, reader, cache="HIT") == saved
    assert call("GET", item, 200, writer, cache="MISS") == saved
    call("GET", item, 403, unprivileged)
    call("GET", item, 401, other)
    call("PUT", item, 403, reader, dto)
    call("DELETE", item, 403, reader)
    updated = call("PUT", item, 200, writer, dict(dto, preco=1590))
    assert updated == dict(saved, preco=1590)
    assert call("GET", item, 200, reader, cache="MISS") == updated
    assert call("GET", route, 200, reader, cache="MISS")["items"] == [updated]
    assert not call("DELETE", item, 204, writer)
    call("GET", item, 404, reader)
    call("PUT", item, 404, writer, dto)
    call("DELETE", item, 404, writer)
    assert not call("GET", route, 200, reader, cache="MISS")["items"]

# Redis indisponível. A leitura autorizada segue pelo banco.
with server(dict(config, ARARA_REDIS_URL="redis://127.0.0.1:1")) as port:
    call("GET", route, 200, reader, cache="BYPASS")
    call("GET", route, 403, unprivileged)

dev = dict(config, ARARA_DEV_NO_AUTH="1")
dev.pop("ARARA_REDIS_URL")
with server(dev) as port:
    assert "securitySchemes" not in call("GET", "/openapi.json", 200)["components"]
    call("GET", route, 200, cache="BYPASS")
    email = call("POST", "/clientes", 422, body={"nome": "Ana", "email": "invalido"})
    assert "email" in email["campos"]
print(f"{requests} verificações HTTP concluídas.")
