"""Valida uma API gerada com JWT real de Keycloak e métricas protegidas."""
import os
from pathlib import Path
import secrets
import subprocess
import sys
import time
from urllib.request import Request, urlopen
from urllib.error import HTTPError
import json

if not __debug__ or os.getenv("ARARA_CLI_E2E") != "1" or len(sys.argv) != 2:
    sys.exit("Use tests/keycloak_e2e.py com o binário da API gerada")

secret = secrets.token_urlsafe(32)
env = {k: v for k, v in os.environ.items() if not k.startswith("E2E_")}
env.update(ARARA_BIND="127.0.0.1:0", ARARA_DEV_NO_AUTH="0", ARARA_ADMIN="1",
           ARARA_METRICS_TOKEN=secret, ARARA_DB_CHECK_CRON="* * * * * *",
           ARARA_SERVICES="privado=https://internal.example.org")
binary = str(Path(sys.argv[1]).resolve(strict=True))
# A opção para desenvolvimento local nunca desativa a autorização administrativa.
local = subprocess.run([binary, "serve"], env=dict(env, ARARA_DEV_NO_AUTH="1"),
                       capture_output=True, text=True, timeout=10)
assert local.returncode and "exige autenticação Keycloak" in local.stderr
proc = subprocess.Popen([binary, "serve"], env=env, stdout=subprocess.PIPE, text=True)
try:
    line = proc.stdout.readline().strip()
    assert line.startswith("Swagger UI em http://127.0.0.1:"), line
    base = line.split()[-1].removesuffix("/docs")
    overview = "/admin/api/overview"
    task = "/admin/api/cron/verificar-banco/"
    checks = 0

    def call(path, user, expected, method="GET"):
        global checks
        token = secret if user == "metrics" else os.getenv(f"E2E_{user}_TOKEN")
        headers = {"Authorization": "Bearer " + token} if token else {}
        try:
            res = urlopen(Request(base + path, method=method, headers=headers), timeout=5)
        except HTTPError as e:
            res = e
        with res:
            assert res.status == expected, (user, path, res.status, expected)
            body = res.read().decode()
            assert secret not in body and "internal.example.org" not in body
            checks += 1
            return body

    call("/admin", None, 200)
    call(overview, None, 401)
    call(overview, "WRONG_AUD", 401)
    call(overview, "metrics", 401)
    call(overview, "WRITER", 403)
    call(overview, "READER", 403)
    call(task + "pause", "OBSERVER", 403, "POST")
    call("/metrics", "OPERATOR", 401)
    assert "arara_http" in call("/metrics", "metrics", 200)
    time.sleep(1.4)
    status = json.loads(call(overview, "OBSERVER", 200))
    assert not status["write"] and status["services"][0]["instances"] == 1
    assert status["jobs"][0]["runs"] >= 1 and not status["jobs"][0]["failures"]
    for action in ["pause", "resume"]:
        call(task + action, "OPERATOR", 204, "POST")
        status = json.loads(call(overview, "OPERATOR", 200))
        assert status["write"] and status["jobs"][0]["paused"] == (action == "pause")
    print(f"Admin, Keycloak, Cron e Prometheus. {checks} verificações HTTP concluídas.")
finally:
    proc.terminate()
    proc.wait(timeout=12)
