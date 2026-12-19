"""Inicia um Keycloak descartável para tests/cli_e2e.py em Linux."""
from contextlib import closing
from http.client import HTTPConnection, HTTPException
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.parse import urlencode

if not __debug__ or os.getenv("ARARA_CLI_E2E") != "1" or len(sys.argv) != 2:
    sys.exit("Use ARARA_CLI_E2E=1 python3 tests/keycloak_e2e.py CAMINHO_DO_BINARIO")
dist = Path(os.environ["KEYCLOAK_HOME"]).resolve(strict=True)
if not (dist / "bin/kc.sh").is_file() or (dist / "data/h2").exists():
    sys.exit("Use uma distribuição limpa do Keycloak, sem banco local.")
with socket.socket() as port_selector:
    port_selector.bind(("127.0.0.1", 0))
    port = port_selector.getsockname()[1]

app = "loja"
roles = ["produtos:read", "produtos:write", "produtos:delete", "tenant:acme", "tenant:bravo"]
grants = {"reader": ["produtos:read", "tenant:acme"], "writer": roles, "no_role": [], "wrong_aud": []}
roles = [*roles, "arara:admin:read", "arara:admin:write"]
roles.append("arara:outbox:retry")
grants.update(recovery=["arara:admin:write", "arara:outbox:retry"], observer=["arara:admin:read"], operator=["arara:admin:write"])
clients = [{"clientId": app, "enabled": True, "bearerOnly": True, "protocol": "openid-connect"}]
users = []
realm = {
    "realm": "arara", "enabled": True, "accessTokenLifespan": 600,
    "roles": {"client": {app: [{"name": role} for role in roles]}},
    "clients": clients, "users": users,
}
for name, assigned in grants.items():
    audience = "other" if name == "wrong_aud" else app
    clients.append({
        "clientId": name, "secret": secrets.token_urlsafe(32), "enabled": True,
        "publicClient": False, "clientAuthenticatorType": "client-secret",
        "serviceAccountsEnabled": True, "standardFlowEnabled": False,
        "directAccessGrantsEnabled": False, "protocol": "openid-connect",
        "protocolMappers": [{
            "name": "audience", "protocol": "openid-connect",
            "protocolMapper": "oidc-audience-mapper",
            "config": {"included.custom.audience": audience, "access.token.claim": "true",
                       "id.token.claim": "false"}
        }],
    })
    users.append({
        "username": "service-account-" + name, "enabled": True,
        "serviceAccountClientId": name, "clientRoles": {app: assigned}
    })


def request(path, data=None):
    with closing(HTTPConnection("127.0.0.1", port, timeout=3)) as conn:
        if data:
            conn.request("POST", path, urlencode(data),
                         {"Content-Type": "application/x-www-form-urlencoded"})
        else:
            conn.request("GET", path)
        response = conn.getresponse()
        if response.status != 200:
            raise ValueError(f"HTTP {response.status} em {path}")
        return json.loads(response.read())


def exercise(server):
    issuer = f"http://127.0.0.1:{port}/realms/arara"
    for _ in range(300):
        if server.poll() is not None:
            raise RuntimeError("O Keycloak encerrou antes de iniciar o teste")
        try:
            if request("/realms/arara/.well-known/openid-configuration")["issuer"] == issuer:
                break
        except (OSError, HTTPException, ValueError):
            pass
        time.sleep(0.3)
    else:
        raise TimeoutError("Keycloak indisponível")
    env = dict(os.environ, ARARA_KEYCLOAK_ISSUER=issuer, ARARA_KEYCLOAK_AUDIENCE=app,
               ARARA_KEYCLOAK_CLIENT_ID=app)
    for client in clients[1:]:
        name = client["clientId"]
        env[f"E2E_{name.upper()}_TOKEN"] = request("/realms/arara/protocol/openid-connect/token", {
            "grant_type": "client_credentials", "client_id": name,
            "client_secret": client["secret"],
        })["access_token"]
    for var in ("ARARA_TENANTS", "ARARA_RATE_LIMIT", "ARARA_RATE_WINDOW_SECONDS", "ARARA_STREAM_ORIGIN"):
        env.pop(var, None)
    scripts = ["cli_e2e.py", "admin_e2e.py", "gateway_e2e.py"]
    if os.getenv("ARARA_TENANT_E2E") == "1":
        scripts += ["tenant_e2e.py", "streams_e2e.py", "distributed_e2e.py"]
    scripts.append("graphql_e2e.py")
    if os.getenv("ARARA_OUTBOX_E2E") == "1":
        scripts.append("platform_e2e.py")
    if os.getenv("ARARA_STACK_LOAD") == "1":
        scripts = ["stack_load.py"]
    for name in scripts:
        script = Path(__file__).with_name(name)
        subprocess.run([sys.executable, script, sys.argv[1]], env=env, check=True)
    return 0


with TemporaryDirectory(prefix="arara-kc-") as tmp:
    work = Path(tmp)
    kc = work / "keycloak"
    shutil.copytree(dist, kc, ignore=shutil.ignore_patterns("data"))
    imports = kc / "data/import"
    imports.mkdir(parents=True)
    (imports / "arara-realm.json").write_text(json.dumps(realm), encoding="utf-8")
    with subprocess.Popen([
        str(kc / "bin/kc.sh"), "start-dev", "--import-realm", "--http-host=127.0.0.1",
        f"--http-port={port}", "--cache=local", "--log-level=warn"
    ], cwd=kc, start_new_session=True, stdin=subprocess.DEVNULL,
        env={"PATH": os.environ["PATH"], "HOME": str(work),
             "JAVA_OPTS_APPEND": "-Xms128m -Xmx480m -XX:ActiveProcessorCount=3"}) as server:
        try:
            sys.exit(exercise(server))
        finally:
            if server.poll() is None:
                os.killpg(server.pid, signal.SIGTERM)
                try:
                    server.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    os.killpg(server.pid, signal.SIGKILL)
                    server.wait()
