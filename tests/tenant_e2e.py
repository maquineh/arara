"""Integração de dois schemas PostgreSQL, duas réplicas, Redis e Keycloak.

Use somente schemas de teste vazios loja_a e loja_b. A aplicação gerada
deve conter o recurso produto descrito em docs/testes-api.md.
"""
from contextlib import closing, contextmanager
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import secrets
from select import select
from subprocess import PIPE, Popen, TimeoutExpired, run
import sys

if not __debug__ or os.getenv("ARARA_CLI_E2E") != "1" or len(sys.argv) != 2:
    sys.exit("Use ARARA_CLI_E2E=1 python3 tests/tenant_e2e.py CAMINHO_DO_BINARIO")
binary = str(Path(sys.argv[1]).resolve(strict=True))
reader, writer, unprivileged = [
    os.environ[f"E2E_{role}_TOKEN"] for role in ("READER", "WRITER", "NO_ROLE")
]
assert os.environ["ARARA_POSTGRES_URL"] and os.environ["ARARA_REDIS_URL"]
config = {k: v for k, v in os.environ.items() if not k.startswith("E2E_")}
config.pop("ARARA_RATE_LIMIT", None)
config.pop("ARARA_RATE_WINDOW_SECONDS", None)
config.update(
    ARARA_BIND="127.0.0.1:0", ARARA_DEV_NO_AUTH="0",
    ARARA_REDIS_PREFIX="tenant-test-" + secrets.token_hex(12),
    ARARA_REDIS_TTL_SECONDS="60", ARARA_TENANTS="acme:loja_a,bravo:loja_b",
)


def command(name):
    return run([binary, name], env=config, stdout=PIPE, text=True, timeout=30, check=True).stdout


@contextmanager
def server(env):
    with Popen([binary, "serve"], env=env, stdout=PIPE, text=True) as proc:
        try:
            if not select([proc.stdout], [], [], 30)[0]:
                raise TimeoutError("A API não iniciou em 30 segundos")
            line = proc.stdout.readline().strip()
            assert line.startswith("Swagger UI em http://127.0.0.1:"), line
            yield int(line.split(":")[-1].split("/")[0])
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except TimeoutExpired:
                proc.kill()
                proc.wait()


requests = 0


def call(port, tenant, method="GET", status=200, *, token=writer, path="/produtos",
         body=None, cache=None, remaining=None):
    global requests
    headers = {"Authorization": "Bearer " + token, "Content-Type": "application/json"}
    if tenant is not None:
        headers["X-Tenant-ID"] = tenant
    payload = json.dumps(body).encode() if body is not None else None
    with closing(HTTPConnection("127.0.0.1", port, timeout=10)) as conn:
        conn.request(method, path, payload, headers)
        res = conn.getresponse()
        data = res.read()
        context = (port, tenant, method, path, status, res.status)
        assert res.status == status, context
        if cache is not None or status >= 400:
            assert res.getheader("X-Arara-Cache") == cache, context
        if remaining is not None:
            assert res.getheader("X-RateLimit-Limit") == "2", context
            assert res.getheader("X-RateLimit-Remaining") == str(remaining), context
            assert int(res.getheader("X-RateLimit-Reset", "0")) > 0, context
        elif status == 201:
            assert res.getheader("X-RateLimit-Limit") is None, context
        if status == 429:
            assert 1 <= int(res.getheader("Retry-After", "0")) <= 60, context
        requests += 1
        return json.loads(data) if data else None


for operation in ("plan", "migrate"):
    ddl = command(operation)
    for schema in ("loja_a", "loja_b"):
        assert f"CREATE TABLE {schema}.produtos " in ddl, (operation, schema)
    assert "CREATE TABLE produtos " not in ddl, operation
assert "Nenhuma alteração" in command("migrate")
print("Plan e migrate qualificados e idempotentes nos dois schemas.")

with server(config) as first, server(config) as second:
    assert first != second
    call(first, None, status=400)
    call(second, "bravo", status=403, token=reader)
    call(first, "acme", status=403, token=unprivileged)
    a = {"nome": "Açaí", "preco": 1000, "ativo": True}
    b = {"nome": "Buriti", "preco": 800, "ativo": False}
    saved_a = call(first, "acme", "POST", 201, body=a)
    saved_b = call(second, "bravo", "POST", 201, body=b)
    assert saved_a["id"] == saved_b["id"] > 0
    assert saved_a == dict(a, id=saved_a["id"]) and saved_b == dict(b, id=saved_b["id"])
    item = f'/produtos/{saved_a["id"]}'

    # Mesmo token e mesmo ID nas duas réplicas, com respostas e caches distintos.
    for tenant, expected in (("acme", saved_a), ("bravo", saved_b)):
        assert call(first, tenant, path=item, cache="MISS") == expected
        assert call(second, tenant, path=item, cache="HIT") == expected
        assert call(second, tenant, cache="MISS")["items"] == [expected]
        assert call(first, tenant, cache="HIT")["items"] == [expected]
    assert call(first, "acme", token=reader, path=item, cache="MISS") == saved_a
    call(first, "bravo", status=403, token=reader, path=item)
    call(second, "bravo", status=403, token=unprivileged, path=item)

    # A atualização de acme invalida a lista e todos os escopos de leitura
    # de acme. Bravo continua lendo o cache original.
    updated = call(second, "acme", "PUT", path=item, body=dict(a, preco=1200))
    assert updated == dict(saved_a, preco=1200)
    assert call(first, "acme", path=item, cache="MISS") == updated
    assert call(first, "acme", token=reader, path=item, cache="MISS") == updated
    assert call(first, "acme", cache="MISS")["items"] == [updated]
    assert call(first, "bravo", path=item, cache="HIT") == saved_b
    assert call(second, "bravo", cache="HIT")["items"] == [saved_b]
    call(first, "acme", "DELETE", 204, path=item)
    call(second, "acme", status=404, path=item)
    assert not call(second, "acme", cache="MISS")["items"]
    assert call(second, "bravo", path=item, cache="HIT") == saved_b
    call(second, "bravo", "DELETE", 204, path=item)
    call(first, "bravo", status=404, path=item)

# Novo prefixo para iniciar com cotas e cache vazios em ambas as réplicas.
limited = dict(config, ARARA_RATE_LIMIT="2", ARARA_RATE_WINDOW_SECONDS="60",
               ARARA_REDIS_PREFIX=config["ARARA_REDIS_PREFIX"] + "-limit")
with server(limited) as first, server(limited) as second:
    assert first != second
    call(first, "acme", cache="MISS", remaining=1)
    call(second, "acme", cache="HIT", remaining=0)
    call(first, "acme", status=429, remaining=0)
    call(second, "acme", status=429, remaining=0)
    call(second, "bravo", cache="MISS", remaining=1)
    call(first, "acme", token=reader, cache="MISS", remaining=1)
    call(second, "bravo", token=reader, status=403)

# Com cota obrigatória, falha do Redis impede o acesso ao handler.
with server(dict(limited, ARARA_REDIS_URL="redis://127.0.0.1:1")) as port:
    call(port, "acme", status=503)
    call(port, "bravo", token=reader, status=403)
print(f"{requests} verificações HTTP de isolamento e cota distribuída concluídas.")
