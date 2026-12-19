"""Integração opt-in. Use o roteiro PostgreSQL descartável em docs/testes-api.md."""
import json
import os
import secrets
import subprocess
import sys
import time
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import pika

if not __debug__ or os.getenv("ARARA_OUTBOX_E2E") != "1" or len(sys.argv) != 2:
    sys.exit("Use ARARA_OUTBOX_E2E=1 pelo tests/keycloak_e2e.py")
binary = str(Path(sys.argv[1]).resolve(strict=True))
prefix = "e2e" + secrets.token_hex(6)
schema = "teste_" + prefix
broker = os.environ["ARARA_RABBITMQ_TEST_URL"]
config = {k: v for k, v in os.environ.items() if not k.startswith("E2E_")}
config.update(ARARA_ADMIN="1", ARARA_EVENT_STORE="1", ARARA_BIND="127.0.0.1:0", ARARA_DEV_NO_AUTH="0",
              ARARA_TENANTS="acme:" + schema, ARARA_OUTBOX="1",
              ARARA_DURABLE_BACKEND="rabbitmq", ARARA_DURABLE_PREFIX=prefix,
              ARARA_DURABLE_GROUPS="default", ARARA_RABBITMQ_URL=broker,
              ARARA_REDIS_PREFIX=prefix, ARARA_GRPC_BIND="127.0.0.1:0",
              ARARA_GRPC_TOKEN=secrets.token_urlsafe(40))
checks = 0


def sql(statement):
    # Somente SQL de teste constante e o nome aleatório gerado acima.
    return subprocess.check_output(
        ["psql", "-XqAt", "-v", "ON_ERROR_STOP=1", "-c", statement.replace("@schema", schema)],
        text=True, timeout=10
    ).strip()


def run(cmd, env=config):
    return subprocess.run([binary, cmd], env=env, text=True, capture_output=True, timeout=30)


@contextmanager
def server(**options):
    with subprocess.Popen([binary, "serve"], env=dict(config, **options),
                          stdout=subprocess.PIPE, text=True) as process:
        try:
            message = process.stdout.readline()
            assert message.startswith("Swagger UI em http://127.0.0.1:")
            yield message.split()[-1].removesuffix("/docs")
        finally:
            process.terminate()
            process.wait(timeout=25)


def http(base, path, status, identity="", method="GET", data=None, confirm=False):
    global checks
    headers = {"X-Tenant-ID": "acme"}
    if identity:
        headers["Authorization"] = "Bearer " + os.environ[f"E2E_{identity}_TOKEN"]
    if confirm:
        headers["X-Arara-Confirm"] = "retry-dead"
    body = None
    if data:
        headers["Content-Type"] = "application/json"
        body = json.dumps(data).encode()
    try:
        response = urlopen(Request(base+path, data=body, headers=headers, method=method), timeout=8)
    except HTTPError as error:
        response = error
    with response as res:
        assert res.status == status, (method, path, status, res.status)
        raw = res.read().decode()
        assert config["ARARA_GRPC_TOKEN"] not in raw and broker not in raw
        checks += 1
        return json.loads(raw) if raw else None


def wait_state(state, count):
    for _ in range(120):
        if int(sql(f"SELECT count(*) FROM @schema.arara_outbox WHERE state_code={state}")) == count:
            return
        time.sleep(.12)
    raise AssertionError(("Estado não observado", state, count))


def inspect_queue():
    import hashlib
    channel_name = prefix + ".events.v1." + hashlib.sha256(b"acme:produtos:default").hexdigest()
    conn = pika.BlockingConnection(pika.URLParameters(broker))
    try:
        channel = conn.channel()
        events = []
        while True:
            method, props, raw = channel.basic_get(channel_name)
            if method is None:
                return events
            event = json.loads(raw)
            assert props.delivery_mode == 2 and props.message_id == event["id"]
            assert event["tenant"] == "acme" and event["topic"] == "produtos"
            events.append(event)
            channel.basic_ack(method.delivery_tag)
    finally:
        conn.close()


view = "/admin/api/overview"
retry = "/admin/api/outbox/retry"
dto = {"nome": "Produto de teste", "preco": 120, "ativo": True}
with TemporaryDirectory() as tmp:
    config["ARARA_SAGA_PATH"] = str(Path(tmp) / "sagas.sqlite")
    sql("CREATE SCHEMA @schema")
    plan = run("plan")
    assert plan.returncode == 0 and "arara_outbox" in plan.stdout and "arara_inbox" in plan.stdout
    assert all(name in plan.stdout for name in ("arara_streams", "arara_events", "arara_views"))
    assert run("serve").returncode != 0
    assert run("migrate").returncode == 0 and "Nenhuma alteração" in run("plan").stdout
    assert run("serve", {k:v for k,v in config.items() if k != "ARARA_DURABLE_BACKEND"}).returncode != 0
    with server(ARARA_RABBITMQ_URL="amqp://127.0.0.1:1/%2f") as first:
        http(first, "/health/live", 200)
        http(first, "/health/ready", 200)
        # Provoque uma falha na gravação do envelope e confira o rollback do produto.
        sql("ALTER TABLE @schema.arara_outbox ADD CONSTRAINT teste_rollback CHECK (false)")
        http(first, "/produtos", 500, "WRITER", "POST", dto)
        assert sql("SELECT count(*) FROM @schema.produtos") == "0"
        sql("ALTER TABLE @schema.arara_outbox DROP CONSTRAINT teste_rollback")
        created = http(first, "/produtos", 201, "WRITER", "POST", dto)
        wait_state(1, 1)
        original = sql("SELECT envelope->>'id' FROM @schema.arara_outbox")
        assert original
        assert sql("SELECT count(*) FROM @schema.produtos") == "1"
    # A API reinicia com o broker disponível e retoma o evento sem novo POST.
    with server() as second:
        wait_state(2, 1)
        stats = http(second, view, 200, "OBSERVER")["integrations"]
        assert stats["outbox"]["published"] == 1 and stats["durable"]["backend"] == "rabbitmq"
        assert stats["grpc"]["serving"] and stats["sagas"]["recent"] == []
        path = "/produtos/" + str(created["id"])
        http(second, path, 200, "WRITER", "PUT", dict(dto, preco=199))
        wait_state(2, 2)
        http(second, path, 204, "WRITER", "DELETE")
        wait_state(2, 3)
        events = inspect_queue()
        assert len(events) == 3 and events[0]["id"] == original
        assert [e["data"]["event"] for e in events] == ["created", "updated", "deleted"]
        assert all(e["data"]["id"] == created["id"] for e in events)
        # Simule esgotamento de tentativas apenas na tabela descartável.
        sql("UPDATE @schema.arara_outbox SET state_code=3,attempts=12 WHERE envelope->'data'->>'event'='deleted'")
        http(second, retry, 401, method="POST", confirm=True)
        for identity in ["OBSERVER", "OPERATOR"]:
            http(second, retry, 403, identity, "POST", confirm=True)
        http(second, retry, 400, "RECOVERY", "POST")
        assert http(second, retry, 200, "RECOVERY", "POST", confirm=True)["requeued"] == 1
        wait_state(2, 3)
        assert inspect_queue() == [events[-1]]
        assert http(second, retry, 200, "RECOVERY", "POST", confirm=True)["requeued"] == 0
    if os.getenv("ARARA_ADMIN_BROWSER") == "1":
        from admin_browser import exercise
        exercise(server, config, http, sql, wait_state)
    del config["ARARA_SAGA_PATH"]
    config.update(ARARA_ADMIN_CLUSTER="1", ARARA_ADMIN_CLUSTER_PREFIX=prefix,
                  ARARA_SAGA_SQL="1", ARARA_SAGA_SCHEMA=schema)
    assert "arara_sagas_v2" in run("plan").stdout
    assert run("serve").returncode != 0
    assert run("migrate").returncode == 0 and "Nenhuma alteração" in run("plan").stdout
    assert run("serve", dict(config, ARARA_ADMIN="0")).returncode != 0
    assert run("serve", dict(config, ARARA_SAGA_PATH="invalido")).returncode != 0
    with server(ARARA_INSTANCE_ID="loja-01") as first, server(ARARA_INSTANCE_ID="loja-02") as second, \
            server(ARARA_INSTANCE_ID="loja-03") as third:
        for base in [first, second, third]:
            http(base, view, 403, "READER")
            http(base, "/produtos?page=1", 200, "READER")
            http(base, "/produtos", 200, "READER")
        if example := os.getenv("ARARA_SAGA_SQL_EXAMPLE"):
            for cmd, target, expected in [("iniciar", first, "pending"), ("retomar", second, "completed")]:
                subprocess.run([example, cmd, prefix], env=config, timeout=15, check=True, capture_output=True)
                saga = http(target, view, 200, "OBSERVER")["integrations"]["sagas"]
                assert saga[expected] == 1, saga
        time.sleep(5.3)
        for index, base in enumerate([first, second, third], 1):
            cluster = http(base, view, 200, "OBSERVER")["cluster"]
            assert cluster["active"] == 3 and cluster["requests"] >= 6, cluster
            assert [x["id"] for x in cluster["instances"] if x["local"]] == [f"loja-0{index}"]
        if os.getenv("ARARA_ADMIN_BROWSER") == "1":
            from admin_browser import check_cluster
            check_cluster(first)
print(f"Outbox e Admin. {checks} verificações HTTP, rollback, reenvio, CQRS, diário SQL e três réplicas do Admin.")
