"""Executado pelo realm descartável de tests/keycloak_e2e.py com ARARA_STACK_LOAD=1."""

import asyncio
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import secrets
from select import select
from subprocess import PIPE, Popen, TimeoutExpired, run
import sys
from tempfile import TemporaryFile
from urllib.parse import unquote, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "perf"))
from stack import CYCLES, LEVELS, ROUNDS, WARMUP, exercise


def local_url(name, scheme, query=""):
    value = urlsplit(os.environ[name])
    if (value.scheme != scheme or value.hostname != "127.0.0.1" or not value.port
            or value.query != query or value.fragment):
        raise ValueError(f"{name} exige {scheme} em 127.0.0.1 com porta e opções do roteiro")
    return value


def settings(schema):
    pg = local_url("ARARA_POSTGRES_URL", "postgresql", "sslmode=require")
    if not (pg.username and pg.password and re.fullmatch("/[a-zA-Z0-9_]+", pg.path)):
        raise ValueError("Informe usuário, senha e banco descartável")
    local_url("ARARA_KEYCLOAK_ISSUER", "http")
    local_url("ARARA_REDIS_URL", "redis")
    base = {k: os.environ[k] for k in ("PATH", "LD_LIBRARY_PATH") if k in os.environ}
    sql = dict(base, PGHOST=pg.hostname, PGPORT=str(pg.port), PGDATABASE=pg.path[1:],
               PGUSER=unquote(pg.username), PGPASSWORD=unquote(pg.password),
               PGSSLMODE="verify-full", PGSSLROOTCERT=os.environ["ARARA_POSTGRES_CA"])
    api = dict(base, ARARA_BIND="127.0.0.1:0", ARARA_TENANTS=f"acme:{schema}",
               ARARA_AUDIT="1", ARARA_AUDIT_KEY=secrets.token_hex(32),
               ARARA_DEV_NO_AUTH="0", ARARA_GRAPHQL="1", ARARA_REDIS_PREFIX=schema)
    for key in ("POSTGRES_URL", "POSTGRES_CA", "REDIS_URL", "KEYCLOAK_ISSUER",
                "KEYCLOAK_AUDIENCE", "KEYCLOAK_CLIENT_ID"):
        api[f"ARARA_{key}"] = os.environ[f"ARARA_{key}"]
    return sql, api


def psql(env, query):
    return run(["psql", "-XAtq", "-v", "ON_ERROR_STOP=1"], input=query,
               env=env, stdout=PIPE, text=True, timeout=30, check=True).stdout.strip()


@contextmanager
def server(binary, env, log):
    run([binary, "migrate"], env=env, stdout=PIPE, check=True, timeout=30)
    with Popen([binary, "serve"], env=env, stdout=PIPE, stderr=log, text=True) as process:
        try:
            if not select([process.stdout], [], [], 30)[0]:
                raise TimeoutError("A API não iniciou em 30 segundos")
            match = re.fullmatch(r"Swagger UI em http://127\.0\.0\.1:(\d+)/docs",
                                 process.stdout.readline().strip())
            if not match:
                raise RuntimeError("Inicialização da loja falhou")
            yield int(match.group(1))
        finally:
            process.terminate()
            try:
                process.wait(timeout=10)
            except TimeoutExpired:
                process.kill()
                process.wait()


def audit(sql, schema, log):
    writes = set()
    requests = set()
    denied = count = 0
    log.seek(0)
    for line in log:
        if not line.startswith("{"):
            continue
        event = json.loads(line)
        if event.get("event") != "arara.http.access":
            continue
        count += 1
        requests.add(event["request_id"])
        if event["outcome"] == "denied" and event["status"] == 401:
            denied += 1
        if event["method"] == "PUT" or event["status"] == 201:
            writes.add((event["request_id"], event["method"], event["actor_id"]))
    # Não inclua identificadores, cabeçalhos ou corpos no relatório.
    commits = psql(sql, f"""
        SELECT request_id, http_method, actor_id FROM {schema}.arara_audit
        WHERE outcome='committed' AND resource_name='produtos' AND tenant_id='acme'
        AND ((http_method='POST' AND action_name='created')
          OR (http_method='PUT' AND action_name='updated'))""").splitlines()
    entries = int(psql(sql, f"SELECT count(*) FROM {schema}.arara_audit"))
    cycles = len(LEVELS) * (WARMUP + CYCLES * ROUNDS)
    matched = (count == len(requests) == 2 + max(LEVELS) + 4 * cycles
               and denied == 1 and entries == len(writes) == max(LEVELS) + cycles
               and writes == {tuple(line.split("|")) for line in commits})
    return {"http": count, "denied": denied, "committed": entries, "matched": matched}


def main(binary):
    schema = "carga_" + secrets.token_hex(8)
    sql, api = settings(schema)
    output = Path(os.environ.get("ARARA_STACK_REPORT", "stack-results.json"))
    if output.exists():
        sys.exit("Escolha um arquivo novo para ARARA_STACK_REPORT")
    tls = psql(sql, """SELECT current_setting('server_version_num'), version
                       FROM pg_stat_ssl WHERE pid=pg_backend_pid() AND ssl""")
    if not re.fullmatch(r"\d+\|TLSv[0-9.]+", tls):
        sys.exit("PostgreSQL sem TLS verificado")
    psql(sql, f"CREATE SCHEMA {schema}")
    try:
        with TemporaryFile(mode="w+", encoding="utf-8") as log:
            with server(binary, api, log) as port:
                result, expected = asyncio.run(asyncio.wait_for(exercise(port), timeout=240))
            result["audit"] = audit(sql, schema, log)
        result["postgres_version"], result["tls"] = tls.split("|")
        rows = psql(sql, f"""SELECT json_agg(t ORDER BY id) FROM
                    (SELECT id, nome, ativo, preco FROM {schema}.produtos) AS t""")
        result["persisted"] = json.loads(rows) == sorted(expected, key=lambda r: r["id"])
    finally:
        psql(sql, f"DROP SCHEMA {schema} CASCADE")
    result["accepted"] = (result["persisted"] and result["audit"]["matched"]
                          and all(r["accepted"] for r in result["runs"]))
    with output.open("x", encoding="utf-8") as file:
        print(json.dumps(result, indent=2), file=file)
    print(f"Carga integrada em {output}. Aprovada = {result['accepted']}")
    return int(not result["accepted"])


if __name__ == "__main__":
    if (not __debug__ or len(sys.argv) != 2 or os.getenv("ARARA_STACK_LOAD") != "1"
            or os.getenv("ARARA_CLI_E2E") != "1" or "E2E_READER_TOKEN" not in os.environ):
        sys.exit("Execute tests/keycloak_e2e.py conforme docs/carga-integrada.md")
    sys.exit(main(Path(sys.argv[1]).resolve(strict=True)))
