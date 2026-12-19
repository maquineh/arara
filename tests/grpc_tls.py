"""Cliente Python, servidor Arara, TLS e certificados efêmeros de mTLS."""
from contextlib import contextmanager
from pathlib import Path
import os
import secrets
import signal
import subprocess
import sys
from tempfile import TemporaryDirectory

import grpc
from grpc_tools import protoc

if len(sys.argv) != 2 or not __debug__:
    sys.exit("Use python3 tests/grpc_tls.py CAMINHO_DO_EXEMPLO_GRPC")

root = Path(__file__).resolve().parents[1]
binary = Path(sys.argv[1]).resolve(strict=True)


@contextmanager
def server(env):
    with subprocess.Popen([binary, "serve"], env=env, text=True, stdout=subprocess.PIPE) as app:
        try:
            line = app.stdout.readline().strip()
            assert line.startswith("gRPC em 127.0.0.1:"), line
            yield line.split()[-1]
        finally:
            if app.poll() is None:
                app.send_signal(signal.SIGINT)
                try:
                    app.wait(timeout=6)
                except subprocess.TimeoutExpired:
                    app.kill()
                    raise
        assert app.returncode == 0


def reject_config(env):
    result = subprocess.run([binary, "serve"], env=env, capture_output=True, timeout=5)
    assert result.returncode != 0 and b"gRPC em" not in result.stdout


def expect_error(code, call, *args, **kwargs):
    try:
        call(*args, **kwargs, timeout=5)
    except grpc.RpcError as exc:
        assert exc.code() == code, exc
    else:
        raise AssertionError(f"o servidor deveria ter recusado a chamada com {code}")


def openssl(*args):
    subprocess.run(["openssl", *args], check=True, capture_output=True, timeout=20)


with TemporaryDirectory(prefix="arara-grpc-") as tmp:
    d = Path(tmp)
    cert, key = d / "cert.pem", d / "key.pem"
    ca, ca_key = d / "clients.pem", d / "clients-key.pem"
    client, client_key = d / "client.pem", d / "client-key.pem"
    request, extensions = d / "client.csr", d / "client.ext"
    extensions.write_text("basicConstraints=critical,CA:FALSE\nextendedKeyUsage=clientAuth\n")
    openssl("req", "-x509", "-newkey", "rsa:2048", "-days", "1", "-nodes",
            "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1",
            "-keyout", key, "-out", cert)
    openssl("req", "-x509", "-newkey", "rsa:2048", "-days", "1", "-nodes",
            "-subj", "/CN=Clientes de teste", "-addext", "basicConstraints=critical,CA:TRUE",
            "-keyout", ca_key, "-out", ca)
    openssl("req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=loja-client",
            "-keyout", client_key, "-out", request)
    openssl("x509", "-req", "-in", request, "-CA", ca, "-CAkey", ca_key, "-days", "1",
            "-set_serial", "1", "-extfile", extensions, "-out", client)
    proto = root / "proto"
    rc = protoc.main([
        "protoc", f"-I{proto}", f"--python_out={tmp}",
        f"--grpc_python_out={tmp}", str(proto / "runtime.proto"),
    ])
    assert rc == 0
    sys.path.insert(0, tmp)
    from runtime_pb2 import GetInfoRequest
    from runtime_pb2_grpc import RuntimeStub

    token = secrets.token_urlsafe(32)
    auth = [("authorization", "Bearer " + token)]
    default_env = {k: v for k, v in os.environ.items() if not k.startswith("ARARA_GRPC_")}
    base = dict(default_env, ARARA_GRPC_BIND="127.0.0.1:0", ARARA_GRPC_TOKEN=token)
    tls = dict(base, ARARA_GRPC_CERT=str(cert), ARARA_GRPC_KEY=str(key))
    mtls = dict(tls, ARARA_GRPC_CLIENT_CA=str(ca))
    reject_config(dict(base, ARARA_GRPC_CLIENT_CA=str(ca)))
    reject_config(dict(tls, ARARA_GRPC_CLIENT_CA=str(d / "ausente.pem")))
    reject_config(dict(tls, ARARA_GRPC_CLIENT_CA=str(extensions)))

    public = grpc.ssl_channel_credentials(cert.read_bytes())
    trusted = grpc.ssl_channel_credentials(cert.read_bytes(), client_key.read_bytes(), client.read_bytes())
    foreign = grpc.ssl_channel_credentials(cert.read_bytes(), key.read_bytes(), cert.read_bytes())

    for label, cfg, credentials in [("TLS", tls, public), ("mTLS", mtls, trusted)]:
        with server(cfg) as target:
            if label == "mTLS":
                for invalid in (public, foreign):
                    with grpc.secure_channel(target, invalid) as channel:
                        expect_error(grpc.StatusCode.UNAVAILABLE, RuntimeStub(channel).GetInfo,
                                     GetInfoRequest(), metadata=auth)
                        expect_error(grpc.StatusCode.UNAVAILABLE,
                                     channel.unary_unary("/grpc.health.v1.Health/Check"), b"")
            with grpc.secure_channel(target, credentials) as channel:
                rpc = RuntimeStub(channel)
                assert channel.unary_unary("/grpc.health.v1.Health/Check")(b"", timeout=5) == b"\x08\x01"
                expect_error(grpc.StatusCode.UNAUTHENTICATED, rpc.GetInfo, GetInfoRequest())
                info = rpc.GetInfo(GetInfoRequest(), timeout=5, metadata=auth)
                assert info.name == "loja" and "arara.v1.Runtime" in info.services
                assert token not in str(info)
                print(f"gRPC via {label}. Python {grpc.__version__} e Arara {info.version} verificados.")
