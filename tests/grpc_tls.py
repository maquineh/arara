"""Cliente Python e servidor Arara usando HTTP/2, TLS e credencial efêmera."""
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

with TemporaryDirectory(prefix="arara-grpc-") as tmp:
    cert, key = (Path(tmp) / name for name in ["cert.pem", "key.pem"])
    subprocess.run([
        "openssl", "req", "-x509", "-newkey", "rsa:2048", "-days", "1", "-nodes",
        "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1",
        "-keyout", str(key), "-out", str(cert),
    ], check=True, capture_output=True)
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
    env = dict(os.environ, ARARA_GRPC_BIND="127.0.0.1:0", ARARA_GRPC_TOKEN=token,
               ARARA_GRPC_CERT=str(cert), ARARA_GRPC_KEY=str(key))
    with subprocess.Popen([binary, "serve"], env=env, text=True, stdout=subprocess.PIPE) as app:
        try:
            line = app.stdout.readline().strip()
            assert line.startswith("gRPC em 127.0.0.1:")
            target = line.split()[-1]
            creds = grpc.ssl_channel_credentials(root_certificates=cert.read_bytes())
            with grpc.secure_channel(target, creds) as channel:
                rpc = RuntimeStub(channel)
                try:
                    rpc.GetInfo(GetInfoRequest(), timeout=5)
                except grpc.RpcError as exc:
                    assert exc.code() == grpc.StatusCode.UNAUTHENTICATED
                else:
                    raise AssertionError("chamada sem credencial foi aceita")
                info = rpc.GetInfo(GetInfoRequest(), timeout=5,
                                   metadata=[("authorization", "Bearer " + token)])
                assert info.name == "loja" and "arara.v1.Runtime" in info.services
                assert token not in str(info)
                print(f"gRPC via TLS. Python {grpc.__version__} e Arara {info.version} verificados.")
        finally:
            if app.poll() is None:
                app.send_signal(signal.SIGINT)
                try:
                    app.wait(timeout=6)
                except subprocess.TimeoutExpired:
                    app.kill()
                    raise
        assert app.returncode == 0
