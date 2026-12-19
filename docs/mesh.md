# Service mesh and mTLS

**English** · [Português (Brasil)](pt-BR/mesh.md) · [All guides](README.md)

Arara supports three independent integrations. You can test mutual TLS (mTLS) for HTTP and gRPC locally before deploying to an Istio cluster.

| Connection | Configuration | Identity checks |
| --- | --- | --- |
| API gateway or service discovery to an HTTPS catalog | `ARARA_MTLS_CA`, `ARARA_MTLS_CERT`, and `ARARA_MTLS_KEY` | Arara checks the server certificate and hostname. The target service must require and verify Arara's client certificate |
| Client to the [gRPC server](grpc.md) | `ARARA_GRPC_CERT`, `ARARA_GRPC_KEY`, and `ARARA_GRPC_CLIENT_CA` | Tonic requires a trusted client certificate chain, including for `Health/Check`. Protected operations also require a bearer token |
| Applications in the cluster | `mesh.enabled` in the [Helm chart](../deploy/helm/arara) | The Istio sidecar authenticates the peer workload and checks the list of identities allowed on each port |

mTLS authenticates the peer on a connection. Keep user, tenant, and operation authorization in Keycloak and your handlers. The application's HTTP server continues to listen for HTTP on port 3000. With the Istio profile, traffic between proxies uses mesh mTLS. Configure TLS on the ingress controller for external connections.

## HTTPS client for the catalog

Mount the PEM files read-only and pass their paths to the process. This example assumes a service named `catalogo` that serves `GET /produtos/1` and `GET /produtos/2`.

```sh
export ARARA_SERVICES=catalogo=https://catalogo.example.org
export ARARA_MTLS_CA=/etc/arara/discovery/ca.crt
export ARARA_MTLS_CERT=/etc/arara/discovery/tls.crt
export ARARA_MTLS_KEY=/etc/arara/discovery/tls.key
cargo run --locked --no-default-features --features gateway --example mtls
```

The [example](../examples/mtls.rs) sends the first request through `Discovery::get`. The second goes through a [gateway](gateway.md) route invoked in memory. Both requests reach the actual catalog through the same client. A gateway transport failure returns 502.

- Set all three variables together. `Discovery::from_env()` needs `ARARA_SERVICES` or `ARARA_DISCOVERY_URL` to create the catalog.
- All destinations in this catalog share the same client identity. The client accepts only HTTPS and trusts the certificate authorities in `ARARA_MTLS_CA`. Use separate `Discovery::with_mtls` instances for different trust domains and restrict write access to the service registry.
- Protect the private key and verify the DNS name or IP address in the server certificate. Roll out a gradual restart of the replicas after rotating the files. For gRPC, use the dedicated client CA described in the [server guide](grpc.md).

The [local test](../tests/http_mtls.py) uses OpenSSL to create temporary CAs and certificates and starts an HTTPS catalog on loopback. It checks the certificate presented on both requests and verifies rejection in seven cases involving invalid configuration or trust. Run it from the framework root with Python 3 and OpenSSL installed.

```sh
cargo build --locked --no-default-features --features gateway --example mtls
python3 tests/http_mtls.py "${CARGO_TARGET_DIR:-target}/debug/examples/mtls"
```

## Istio with sidecars

The chart requires a cluster with Istio already installed in sidecar mode, injection enabled in the namespace, and the `security.istio.io/v1` resources available. Use an existing ServiceAccount dedicated to the API with only the necessary permissions. The application disables automatic mounting of the Kubernetes token. Ask the cluster administrator to verify the tokens the injector projects for the proxy, CNI compatibility, and admission policies.

Save this block in `malha.yaml` and adjust the source identities. The example uses the `cluster.local` trust domain and the `loja-api` destination account.

```yaml
mesh:
  enabled: true
  serviceAccount: loja-api
  allowedPrincipals:
    - cluster.local/ns/comercio/sa/checkout
    - cluster.local/ns/operacoes/sa/observador
networkPolicy:
  enabled: true
  allowedNamespaces: [comercio, operacoes]
```

The chart generates two resources with the same selector as the API Deployment.

- [PeerAuthentication](https://istio.io/latest/docs/reference/config/security/peer_authentication/) enforces `STRICT` mode on connections to the API proxy. Check that [Auto mTLS](https://istio.io/latest/docs/ops/configuration/traffic-management/tls-configuration/) is active and that no destination rule disables mTLS.
- [AuthorizationPolicy](https://istio.io/latest/docs/reference/config/security/authorization-policy/) allows the listed principals to reach port 3000 and, when `grpc.enabled` is on, port 50051. Specify full identities without wildcards. Review other policies in the namespace and at the mesh root because additional `ALLOW` rules can expand access. For Ingress, include the controller in the mesh and authorize its identity and namespace.

The Deployment requests [proxy injection](https://istio.io/latest/docs/setup/additional-setup/sidecar-injection/) and [probe rewriting](https://istio.io/latest/docs/ops/configuration/mesh/app-health-check/). Before the API starts, the `verify-istio` container checks whether the injector populated the `sidecar.istio.io/status` annotation. This check requires `/bin/sh` in the image and blocks startup if the namespace has injection disabled. Also verify that the proxy is present and ready.

The `plan` and `migrate` Jobs request `sidecar.istio.io/inject=false` and use only the DDL connection and database files. Make sure these Jobs can reach the database over TLS. If your environment requires Jobs to join the mesh, adapt the Jobs and the sidecar shutdown sequence before installing.

### Add application-level mTLS

These settings work independently of `mesh.enabled`. Merge only the integrations you need into `valores.yaml`. Create the Secrets in the same namespace. Keep private keys out of the values file.

```yaml
grpc:
  enabled: true
  tlsSecret: loja-grpc
  clientCaSecret: loja-clientes
discovery:
  tlsSecret: loja-catalogo
settings:
  ARARA_SERVICES: catalogo=https://catalogo.example.org
```

The `loja-grpc` Secret holds the server's `tls.crt` and `tls.key`. The `loja-clientes` Secret supplies `ca.crt` for verifying gRPC client certificates. Set `ARARA_GRPC_TOKEN` in the runtime Secret. When the mesh is active, the gRPC port uses [`appProtocol: tcp`](https://istio.io/latest/docs/ops/configuration/traffic-management/protocol-selection/). The proxies carry the application's TLS traffic as an opaque stream. Mesh policy checks the port and principal, while the server authorizes individual methods.

The `loja-catalogo` Secret contains `ca.crt` for the catalog's CA and `tls.crt` and `tls.key` for Arara's client identity. All three files mount at `/etc/arara/discovery`.

### Check the deployment before and after installation

Use the `valores.yaml` file from the [deployment guide](kubernetes.md). The first check runs locally. The example uses the `loja` release in the `aplicacoes` namespace.

```sh
helm template loja deploy/helm/arara -n aplicacoes -f valores.yaml -f malha.yaml > api-malha.yaml
istioctl validate -f api-malha.yaml
istioctl analyze --use-kube=false --failure-threshold Error api-malha.yaml
```

Check the current `kubectl` context. Include `-f malha.yaml` in the planning, migration, and installation steps of the [Helm guide](kubernetes.md). After installation, verify the proxy and effective policies.

```sh
kubectl -n aplicacoes get pods -l app.kubernetes.io/instance=loja
kubectl -n aplicacoes get peerauthentication,authorizationpolicy arara-loja
istioctl proxy-status
```

From a test Pod with a sidecar and an authorized identity, call `http://arara-loja.aplicacoes.svc:3000/health/live` and expect HTTP 200. Repeat with a test account outside the allowlist and confirm that access is denied. If the application runs the gRPC server, also test the client certificate and bearer token. Local file validation cannot verify injection, mesh-issued certificates, existing policies, or connectivity between Pods.
