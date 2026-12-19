# gRPC in Arara

**English** · [Português (Brasil)](pt-BR/grpc.md) · [All guides](README.md)

The `grpc` feature uses Tonic and Protocol Buffers over HTTP/2. The application listens on a dedicated gRPC port and can keep serving HTTP on its usual port. The `platform` feature enables this integration in the generated API's `serve` command. Existing REST routes retain their HTTP contracts. Business services exposed over gRPC define their own contracts and handlers.

## Quick test

Run the [example](../examples/grpc.rs) from the framework root. It starts a server on loopback with a temporary port and token. The client checks the server's health, calls `GetInfo`, and shuts down the server.

```sh
cargo run --locked --no-default-features --features grpc --example grpc
```

To keep the example server running until you press Ctrl+C, set the environment variables and use `serve`.

```sh
export ARARA_GRPC_BIND=127.0.0.1:50051
export ARARA_GRPC_TOKEN="$(openssl rand -hex 32)"
cargo run --locked --no-default-features --features grpc --example grpc -- serve
```

For an application created with `arara new`, set the same variables and run `cargo run -- serve` after configuring the database, applying migrations, and setting up HTTP authentication. The generated API starts both servers. The `plan` and `migrate` commands leave the gRPC port closed.

| Variable | Effect |
| --- | --- |
| `ARARA_GRPC_BIND` | IP address and port, for example `127.0.0.1:50051`. The gRPC server stays off when this variable is unset. |
| `ARARA_GRPC_TOKEN` | Dedicated service secret, required when the port is enabled. Use 32 to 256 ASCII characters consisting of letters, digits, `_`, and `-`. |
| `ARARA_GRPC_CERT` | Path to the PEM file containing the server certificate chain. |
| `ARARA_GRPC_KEY` | Path to the PEM file containing the private key. |
| `ARARA_GRPC_CLIENT_CA` | Path to the PEM bundle of trusted CAs for client certificates. Setting this variable makes mTLS mandatory. |

The server requires TLS when listening on a non-loopback IP address. Configure the certificate and key together and make sure the client trusts the issuing CA. In containers, mount both files from a Secret and use a certificate whose subject alternative names (SANs) include the service's DNS name.

### Require a client certificate

To enable mTLS, set all three file variables on the server. Keep `ARARA_GRPC_BIND` and `ARARA_GRPC_TOKEN` set.

```sh
export ARARA_GRPC_CERT=/etc/arara/grpc/tls.crt
export ARARA_GRPC_KEY=/etc/arara/grpc/tls.key
export ARARA_GRPC_CLIENT_CA=/etc/arara/grpc-client-ca/ca.crt
```

When configuring the server in Rust, pass the file contents as `Vec<u8>` to `Grpc::new(nome, bind, token)?.mtls(cert, chave, ca_clientes)`. The client must present an identity trusted by the client CA and trust the CA that issued the server certificate. This example uses a Tonic client generated from Arara's contract.

```rust
use arara::grpc::{
    authorized, tonic::transport::{Certificate, Channel, ClientTlsConfig, Identity},
    v1::{GetInfoRequest, runtime_client::RuntimeClient},
};

let tls = ClientTlsConfig::new()
    .ca_certificate(Certificate::from_pem(std::fs::read("servidores.crt")?))
    .identity(Identity::from_pem(
        std::fs::read("cliente.crt")?,
        std::fs::read("cliente.key")?,
    ));
let channel = Channel::from_static("https://catalogo.example.org:50051")
    .tls_config(tls)?
    .connect()
    .await?;
let mut client = RuntimeClient::new(channel);
let token = std::env::var("ARARA_GRPC_TOKEN")?;
let response = client.get_info(authorized(GetInfoRequest {}, &token)?).await?;
```

The server rejects incomplete certificate, key, or required CA settings. When mTLS is enabled, it closes connections without a trusted certificate before routing any RPC. Clients with a valid chain still need application authorization for protected methods. Use a dedicated CA for the intended set of clients. The monitor reports mTLS status through `snapshot().mtls`. To combine mTLS with Istio, see [Service mesh](mesh.md).

## Contracts and permissions

| RPC | Access | Response |
| --- | --- | --- |
| `grpc.health.v1.Health/Check` | No bearer token required after the configured handshake | Server status for an empty name, or status of the named service. An unknown name returns `NOT_FOUND` |
| `grpc.health.v1.Health/Watch` | Bearer token | Stream of status changes, including `NOT_SERVING` during shutdown |
| `arara.v1.Runtime/GetInfo` | Bearer token | Name, Arara version, uptime in seconds, and registered services |
| Methods added through `Grpc::service` | Bearer token | Application-defined contract |

Use the [Runtime contract](../proto/runtime.proto) to generate clients in other languages. Send exactly one `authorization` metadata entry with the value `Bearer <token>`. The server returns `UNAUTHENTICATED` for missing, invalid, or duplicate credentials. In Rust, `arara::grpc::authorized(mensagem, token)` builds the request. The server removes the secret before invoking the handler.

All services on this listener share the same credential. Each authorized client can call every protected method. If you need rules per user, tenant, or operation, check identity and permissions in the business service. Keycloak HTTP RBAC does not automatically apply to RPCs. The health service reports the status of the server and registered services. Its checks exclude the database, Kafka, and RabbitMQ.

## Register a service

The [sample catalog](../proto/catalogo.proto) defines `Consultar` with a single response and `Listar` with a stream of products. See the [runnable implementation](../tests/grpc.rs) for the `Catalogo` trait and generated client. On your own server, register `CatalogoServer::new(Estoque)` before startup. Each service name must be unique.

```rust
use arara::grpc::Grpc;

let grpc = Grpc::from_env("loja")?.ok_or("gRPC disabled")?;
let server = grpc
    .service(CatalogoServer::new(Estoque))?
    .start()
    .await?;
let monitor = server.monitor();
println!("Registered services {:?}", monitor.snapshot().services);
tokio::signal::ctrl_c().await?;
server.shutdown().await?;
```

Keep `Running` alive while the server is active. The `start` method binds the port before returning. The `shutdown` method signals the server to drain and waits up to three seconds. A stream that stays open can cause `Error::Drain`. The server allows 30 seconds to produce the initial response. After that, the handler and client determine the stream's lifetime.

The generated project provides [Arara Admin](admin.md) with a `GrpcMonitor`. Per-instance counters include health checks and authentication failures. Error counts include failure statuses in headers or trailers and body read errors. The monitor counts calls that reach the router without accumulating stream messages or recording metadata, tokens, or bodies. Handshake failures and disconnects before the final status may go uncounted.

## Test and regenerate

The repository includes generated Rust sources. Standard builds run without `protoc`. To update both contracts, install `protoc` on your PATH or set `PROTOC` to the binary path. The [generation script](../proto/generate.sh) runs `tonic-prost-build` 0.14.11 in a temporary directory.

```sh
sh proto/generate.sh
cargo test --locked --no-default-features --features grpc --test grpc
```

The [interoperability test](../tests/grpc_tls.py) uses Python, OpenSSL, and temporary certificates. It generates the Python client from `runtime.proto` and starts the Rust server on loopback, first with TLS and then with mTLS. It tests rejection of requests without a token, an authorized query, and configuration failures. In the mTLS phase it also calls `Health/Check` and `GetInfo` with no client certificate and with a certificate issued by another CA. The client may print TLS alerts for these rejected connections.

```sh
python3 -m venv /tmp/arara-grpc-venv
. /tmp/arara-grpc-venv/bin/activate
python3 -m pip install grpcio grpcio-tools
cargo build --locked --no-default-features --features grpc --example grpc
python3 tests/grpc_tls.py "${CARGO_TARGET_DIR:-target}/debug/examples/grpc"
```
