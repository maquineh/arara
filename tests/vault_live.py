"""Valida o bootstrap com um Vault dev TLS efêmero, exclusivo ao loopback."""

import argparse
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import tempfile
import time
from urllib.parse import urlsplit


def exercise_app(app, settings, payload, request, path):
    """Exige a API de exemplo e PostgreSQL de teste vazio em loopback."""
    pg = os.environ["ARARA_TEST_PG_URL"]
    url = urlsplit(pg)
    if (url.hostname not in {"127.0.0.1", "::1"} or url.path != "/arara_test"
            or url.query != "sslmode=require"):
        raise RuntimeError("O teste exige arara_test em loopback com sslmode=require")
    request("POST", path, {"data": {**payload, "ARARA_POSTGRES_URL": pg}})
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    config = {
        **settings,
        "ARARA_BIND": f"127.0.0.1:{port}",
        "ARARA_DEV_NO_AUTH": "1",
        "ARARA_AUDIT": "1",
        "ARARA_VAULT_REQUIRED": "ARARA_POSTGRES_URL,ARARA_AUDIT_KEY",
        "ARARA_POSTGRES_CA": os.environ["ARARA_TEST_PG_CA"],
        "ARARA_POSTGRES_URL": "overridden",
    }

    def check_output(output):
        if any(value.encode() in output for value in (pg, url.password, *payload.values()) if value):
            raise RuntimeError("Credencial exposta pela API gerada")

    for command in ("plan", "migrate"):
        result = subprocess.run([app, command], env=config, timeout=25, capture_output=True)
        check_output(result.stdout + result.stderr)
        if result.returncode or b"arara_audit" not in result.stdout.lower():
            raise RuntimeError(f"Falha no comando {command} com auditoria")

    def query(method, route, data=None, auth=None):
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
        try:
            headers = {"Content-Type": "application/json"}
            if auth:
                headers["Authorization"] = f"Bearer {auth}"
            conn.request(method, route, json.dumps(data) if data else None, headers)
            response = conn.getresponse()
            return response.status, response.read()
        finally:
            conn.close()

    api = subprocess.Popen([app, "serve"], env=config,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        for _ in range(150):
            if api.poll() is not None:
                raise RuntimeError("API encerrou durante a inicialização")
            try:
                if query("GET", "/health/ready")[0] == 200:
                    break
            except OSError:
                pass
            time.sleep(0.1)
        else:
            raise TimeoutError("API não iniciou")
        if (query("GET", "/metrics")[0] != 401 or
                query("GET", "/metrics", auth=payload["ARARA_METRICS_TOKEN"])[0] != 200):
            raise RuntimeError("Falha no token de métricas")
        item = {"nome": "Café", "preco": 1500, "ativo": True}
        status, body = query("POST", "/produtos", item)
        if status != 201:
            raise RuntimeError(f"POST /produtos devolveu HTTP {status}")
        status, saved = query("GET", f'/produtos/{json.loads(body)["id"]}')
        if status != 200 or json.loads(saved)["nome"] != item["nome"]:
            raise RuntimeError("Falha ao consultar o produto criado")
    finally:
        api.terminate()
        try:
            out, err = api.communicate(timeout=10)
        except subprocess.TimeoutExpired:
            api.kill()
            out, err = api.communicate()
        check_output(out + err)
    if not any(b"arara.http.access" in line and b'"status":201' in line
               for line in err.splitlines()):
        raise RuntimeError("Falta o registro de acesso do POST")
    print("API gerada OK (Vault, PostgreSQL com TLS, métricas, auditoria, POST e GET)")


def run(vault, example, home, app):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    address = f"127.0.0.1:{port}"
    ca = home / "vault-ca.pem"
    root = secrets.token_hex(32)
    env = {"HOME": str(home), "PATH": os.environ["PATH"]}
    server = subprocess.Popen(
        [vault, "server", "-dev", "-dev-no-store-token", "-dev-tls", f"-dev-tls-cert-dir={home}",
         f"-dev-listen-address={address}"],
        env={**env, "VAULT_DEV_ROOT_TOKEN_ID": root},
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )

    def request(method, path, payload=None):
        tls = ssl.create_default_context(cafile=str(ca))
        conn = http.client.HTTPSConnection("127.0.0.1", port, context=tls, timeout=3)
        try:
            body = json.dumps(payload) if payload is not None else None
            conn.request(method, f"/v1/{path}", body,
                         {"X-Vault-Token": root, "Content-Type": "application/json"})
            response = conn.getresponse()
            if response.status not in (200, 204):
                raise RuntimeError(f"Vault dev retornou HTTP {response.status}")
            return json.loads(response.read() or b"{}")
        finally:
            conn.close()

    try:
        for _ in range(150):
            if server.poll() is not None:
                raise RuntimeError("Vault dev encerrou antes de aceitar conexões")
            try:
                request("GET", "sys/health")
                break
            except (OSError, RuntimeError):
                time.sleep(0.1)
        else:
            raise TimeoutError("Vault dev não iniciou")

        path = "secret/data/loja/api"
        payload = {"ARARA_AUDIT_KEY": secrets.token_hex(32),
                   "ARARA_METRICS_TOKEN": secrets.token_urlsafe(32)}
        request("POST", path, {"data": payload})
        request("PUT", "sys/policies/acl/arara",
                {"policy": f'path "{path}" {{ capabilities = ["read"] }}'})
        token = request("POST", "auth/token/create",
                        {"policies": ["arara"], "no_default_policy": True,
                         "ttl": "1m", "renewable": False})["auth"]["client_token"]
        file = home / "token"
        file.touch(mode=0o600)
        file.write_text(token + "\n", encoding="ascii")
        settings = {
            **env,
            "ARARA_VAULT_CA": str(ca),
            "ARARA_VAULT_ADDR": f"https://{address}",
            "ARARA_VAULT_PATH": "loja/api",
            "ARARA_VAULT_REQUIRED": ",".join(payload),
            "ARARA_VAULT_TOKEN_FILE": str(file),
        }

        def check(config, should_start):
            result = subprocess.run([example], env=config, timeout=12, capture_output=True)
            for value in (root, token, *payload.values()):
                if value.encode() in result.stdout + result.stderr:
                    raise RuntimeError("Credencial exposta pelo exemplo")
            if should_start:
                if result.returncode or not result.stdout.rstrip().endswith(b"= 2"):
                    raise RuntimeError("Bootstrap com TLS e token de leitura falhou")
            elif not result.returncode or result.stdout:
                raise RuntimeError("A aplicação iniciou após uma falha do Vault")

        check(settings, True)
        check({**settings, "ARARA_VAULT_TYPO": "typo"}, False)
        check({k: v for k, v in settings.items() if k != "ARARA_VAULT_CA"}, False)
        check({**settings, "ARARA_VAULT_PATH": "outro/servico"}, False)
        check({**settings, "ARARA_VAULT_REQUIRED": "ARARA_POSTGRES_URL",
               "ARARA_POSTGRES_URL": "fallback"}, False)
        if app:
            exercise_app(app, settings, payload, request, path)
        request("POST", path, {"data": {**payload, "ARARA_DEV_NO_AUTH": "1"}})
        check(settings, False)
        request("DELETE", path)
        check(settings, False)
        print("Vault dev TLS OK (KV v2, ACL, bootstrap e rejeição de configurações inseguras)")
    finally:
        server.terminate()
        try:
            server.wait(timeout=5)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--vault", default="vault", help="Executável do HashiCorp Vault")
    parser.add_argument("--example", default=str(
        Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug/examples/vault"))
    parser.add_argument("--app", help="API produtos do guia. Migra um arara_test descartável")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="arara-vault-") as tmp:
        run(args.vault, args.example, Path(tmp), args.app)
