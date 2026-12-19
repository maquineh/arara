"""Verifica mTLS real entre Discovery, Gateway e um catálogo HTTPS local."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Thread
import os
import ssl
import subprocess
import sys

if len(sys.argv) != 2 or not __debug__:
    sys.exit("Use python3 tests/http_mtls.py CAMINHO_DO_EXEMPLO_MTLS")

binary = Path(sys.argv[1]).resolve(strict=True)
default_env = {k: v for k, v in os.environ.items() if not k.startswith("ARARA_")}


class Catalog(BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.requests.append((self.path, self.connection.getpeercert(binary_form=True)))
        data = b'{"ok":true}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


def openssl(*args):
    subprocess.run(["openssl", *args], check=True, capture_output=True, timeout=20)


def ca(name):
    key, cert = tmp / f"{name}.key", tmp / f"{name}.crt"
    openssl("req", "-x509", "-nodes", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
            "-subj", f"/CN={name}", "-days", "1", "-keyout", key, "-out", cert,
            "-addext", "basicConstraints=critical,CA:TRUE")
    return key, cert


def leaf(issuer, name, usage, serial, san=""):
    key, cert = tmp / f"{name}.key", tmp / f"{name}.crt"
    request, ext = tmp / f"{name}.csr", tmp / f"{name}.ext"
    ext.write_text(f"basicConstraints=critical,CA:FALSE\nextendedKeyUsage={usage}\n{san}")
    openssl("req", "-nodes", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
            "-subj", f"/CN={name}", "-keyout", key, "-out", request)
    openssl("x509", "-req", "-in", request, "-CAkey", issuer[0], "-CA", issuer[1],
            "-set_serial", str(serial), "-extfile", ext, "-days", "1", "-out", cert)
    return key, cert


def run(config):
    result = subprocess.run([binary], env=dict(default_env, **config), text=True,
                            capture_output=True, timeout=15)
    assert "PRIVATE KEY" not in result.stdout + result.stderr
    return result


with TemporaryDirectory(prefix="arara-mtls-") as directory:
    tmp = Path(directory)
    hosts, clients = ca("hosts"), ca("clients")
    key, cert = leaf(hosts, "catalogo", "serverAuth", 1, "subjectAltName=IP:127.0.0.1\n")
    valid = leaf(clients, "arara", "clientAuth", 2)
    foreign = leaf(hosts, "externo", "clientAuth", 3)

    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert, key)
    ctx.verify_mode = ssl.CERT_REQUIRED
    ctx.load_verify_locations(cafile=clients[1])
    with ThreadingHTTPServer(("127.0.0.1", 0), Catalog) as server:
        server.socket = ctx.wrap_socket(server.socket, server_side=True)
        server.requests = []
        worker = Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            port = server.server_port
            env = dict(ARARA_SERVICES=f"catalogo=https://127.0.0.1:{port}",
                       ARARA_MTLS_CA=str(hosts[1]), ARARA_MTLS_CERT=str(valid[1]),
                       ARARA_MTLS_KEY=str(valid[0]))
            for unset in ("ARARA_MTLS_CA", "ARARA_MTLS_CERT", "ARARA_MTLS_KEY"):
                result = run({k: v for k, v in env.items() if k != unset})
                assert result.returncode == 1 and not result.stdout, (unset, result)
            result = run(dict(env, ARARA_SERVICES=f"catalogo=http://127.0.0.1:{port}"))
            assert result.returncode == 1 and not result.stdout, result
            for invalid in (dict(ARARA_MTLS_CA=str(clients[1])),
                            dict(ARARA_MTLS_CERT=str(foreign[1]), ARARA_MTLS_KEY=str(foreign[0])),
                            dict(ARARA_SERVICES=f"catalogo=https://localhost:{port}")):
                result = run(dict(env, **invalid))
                assert result.returncode == 1, result
                assert "Discovery indisponível. Gateway HTTP 502." in result.stdout, result
            assert server.requests == [], "uma chamada com TLS inválido chegou ao catálogo"
            result = run(env)
            assert result.returncode == 0 and "Discovery OK. Gateway HTTP 200." in result.stdout, result
            der = ssl.PEM_cert_to_DER_cert(valid[1].read_text())
            assert server.requests == [("/produtos/1", der), ("/produtos/2", der)]
            print("Discovery e Gateway. mTLS verificado, 2 leituras e 7 cenários de recusa.")
        finally:
            server.shutdown()
            worker.join(timeout=5)
