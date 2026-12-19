# Kubernetes and Helm

**English** · [Português (Brasil)](pt-BR/kubernetes.md) · [All guides](README.md)

The generated application uses the same image for `plan`, `migrate`, and `serve`. The [Helm chart](../deploy/helm/arara) installs the API by default. The [native manifests](../deploy/kubernetes) are the rendered output for the `loja` example. The [operator](operator.md) can also manage the HTTP API. Choose one deployment method per application. Provision the database, Keycloak, message brokers, Redis, and image registry separately.

## Prepare the image and credentials

1. Run `arara new loja`, add your resources, and build the image from the project using the [framework build context](docker.md). Keep the `platform` feature enabled for platform integrations. The binary must support all three commands and respond to `/health/live` and `/health/ready`.
2. Publish the image to a registry the cluster can reach. Replace the example domains throughout the configuration. In production, set `image.digest` to `sha256:` followed by the 64 hexadecimal digits of the approved image digest. Set `image.pullSecret` if needed.
3. Choose an existing namespace. Create two Secrets with distinct names and keys that match the environment variable names. For PostgreSQL, each Secret needs an `ARARA_POSTGRES_URL` that uses TLS. For a private CA, mount `databaseFilesSecret` and set `ARARA_POSTGRES_CA=/etc/arara/db/ca.pem`. The file Secret must contain `ca.pem`.
4. Set the Keycloak HTTPS issuer, audience, and client ID. The container runs with UID and GID 10001, a read-only root filesystem, and no Kubernetes service account token. Grant this user read access to the certificate and database client libraries.
5. Check your kubectl context and namespace policies. Render the manifests locally first. The `kubectl create`, `patch`, `apply`, and `helm upgrade` commands below modify the selected cluster.

| Secret | Contents |
| --- | --- |
| `existingSecret`, default `loja-runtime` | API connection credentials with read, write, and metadata query privileges. For the outbox, grant DML privileges on its table. Include only the tokens and service connections the API uses |
| `migrationSecret`, default `loja-ddl` | Credentials for the same database with permission to review and apply DDL. If you use multiple schemas, match the API's schemas and name resolution rules |
| `databaseFilesSecret` | Trust files shared by the API and Jobs, mounted at `/etc/arara/db`. Keep administrative credentials out of this mount |
| `grpc.tlsSecret` | gRPC server certificate and key in `tls.crt` and `tls.key` |
| `grpc.clientCaSecret` | CA certificate in `ca.crt` for verifying mandatory gRPC client certificates |
| `discovery.tlsSecret` | `ca.crt`, `tls.crt`, and `tls.key` for the HTTPS client used by the gateway and service discovery |
| `ingress.tlsSecret` | Certificate and key for the HTTPS host, used by the Ingress controller |

For Oracle, include a compatible Instant Client in the image and configure the native library loader. Use TCPS for `ARARA_ORACLE_DSN` and set `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD`, and `TNS_ADMIN` as described in the [database guide](bancos.md). If the wallet authenticates the user, keep runtime and DDL credentials separate. Mount only files both accounts may read in the shared certificate volume.

Keep credentials out of the Helm values file and command line. Import only trusted variables through `envFrom`. Configure ports, replicas, journal paths, and administrative access in the chart. After rotating a Secret used for environment variables, schedule a restart of the replicas to pick up the changes.

## Review and install with Helm

Use Kubernetes 1.27 or later, Helm 3, and kubectl. Save the public settings in `valores.yaml`. The example uses `loja` as the release name.

```yaml
image:
  repository: registry.example.org/equipe/loja
  tag: "0.1.0"
existingSecret: loja-runtime
migrationSecret: loja-ddl
settings:
  ARARA_KEYCLOAK_ISSUER: https://id.example.org/realms/comercio
  ARARA_KEYCLOAK_AUDIENCE: loja
  ARARA_KEYCLOAK_CLIENT_ID: loja
```

Run these commands from the directory containing `deploy/`. Review the YAML and image for each resource. For multiple tenants, create the schemas and set the mapping, for example `tenants: "acme:loja_a,bravo:loja_b"`, before all three steps. Use the same values for `audit.enabled`, `outbox.enabled`, `eventStore.enabled`, `saga.sql`, and `saga.schema` in the Jobs and the server. If you enable the Istio profile, include the [mesh settings](mesh.md) from the planning stage onward.

```sh
ns=aplicacoes
chart=deploy/helm/arara
helm lint "$chart" --strict -f valores.yaml
helm template loja "$chart" -n "$ns" -f valores.yaml
helm template loja "$chart" -n "$ns" -f valores.yaml --set mode=plan > plano.yaml
helm template loja "$chart" -n "$ns" -f valores.yaml --set mode=migrate > migracao.yaml
```

The chart uses `mode=plan` and `mode=migrate` for separate Jobs. Keep `mode=api` for the long-running release. The planning Job prints the SQL for review.

```sh
kubectl -n "$ns" create -f plano.yaml
kubectl -n "$ns" wait --for=condition=complete job/arara-loja-plan --timeout=16m
kubectl -n "$ns" logs job/arara-loja-plan
```

Before creating the migration Job, check the SQL, permissions, backward compatibility, and database recovery procedure. The Job starts **suspended**. The `patch` command starts the DDL. Run only one migration at a time for each database and schema.

```sh
kubectl -n "$ns" create -f migracao.yaml
kubectl -n "$ns" patch job arara-loja-migrate --type=merge -p '{"spec":{"suspend":false}}'
kubectl -n "$ns" wait --for=condition=complete job/arara-loja-migrate --timeout=16m
kubectl -n "$ns" logs job/arara-loja-migrate
```

Each Job has a 15-minute deadline, allows no retries, and expires one day after completion. To repeat a Job before it expires, use a different release name in `helm template` and update the inspection commands accordingly. If a migration's outcome is uncertain, review the database state and plan before retrying. Rolling back a Deployment does not undo DDL.

Install the API after the migration succeeds and you have verified the runtime account's grants.

```sh
helm upgrade --install loja "$chart" -n "$ns" -f valores.yaml --wait --timeout 5m
kubectl -n "$ns" rollout status deployment/arara-loja
kubectl -n "$ns" port-forward service/arara-loja 3000:3000
```

In another terminal, run `curl -fsS http://127.0.0.1:3000/health/ready`. The readiness probe has two seconds to open and roll back a transaction. Failures and timeouts return HTTP 503. The liveness probe calls `/health/live` without opening a database connection.

## Install without Helm

Set the same image and Secrets in `deploy/kubernetes/plan.yaml`, `migrate.yaml`, and `api.yaml`. Follow the Job steps above, replacing `plano.yaml` with `deploy/kubernetes/plan.yaml` and `migracao.yaml` with `deploy/kubernetes/migrate.yaml`. The native manifest also requires you to resume the suspended Job. Then run `kubectl -n "$ns" apply -f deploy/kubernetes/api.yaml`. Avoid applying the entire directory. To export another profile without requiring Helm in the cluster, run `helm template` for each mode in CI.

## Gateway, gRPC, and messaging

Add the following options to `valores.yaml`. Merge all `settings` keys into a single map. The gateway route requires the `estoque:read` client role. gRPC clients must trust the certificate for the service address and send the token for the protected query.

```yaml
settings:
  ARARA_ADMIN: "1"
  ARARA_SERVICES: estoque=https://estoque.example.org
  ARARA_GATEWAY_ROUTES: '[{"prefix":"/gateway/estoque","service":"estoque","methods":["GET"],"role":"estoque:read"}]'
  ARARA_DURABLE_BACKEND: kafka
  ARARA_DURABLE_PREFIX: loja-prod
  ARARA_DURABLE_GROUPS: estoque,auditoria
  ARARA_KAFKA_BROKERS: kafka-1.example.org:9093,kafka-2.example.org:9093
  ARARA_KAFKA_TLS: "1"
outbox:
  enabled: true
grpc:
  enabled: true
  tlsSecret: loja-grpc-tls
```

- **Kafka** uses TLS by default. For SASL/SCRAM-SHA-512, provide both `ARARA_KAFKA_USERNAME` and `ARARA_KAFKA_PASSWORD` in the runtime Secret. Check topics, retention, and consumer permissions.
- **RabbitMQ** uses `ARARA_DURABLE_BACKEND: rabbitmq`. Remove the Kafka options and set `ARARA_RABBITMQ_URL` to an AMQPS URL in the API Secret. Share the prefix and groups across replicas. Use a distinct prefix for each environment.
- **Outbox** requires a messaging backend for `serve`. Apply the outbox migration plan first. Consumers must tolerate duplicate deliveries, including after a restart.
- **gRPC** uses port 50051 on the internal Service and a TLS Secret mounted at `/etc/arara/grpc`. Set `ARARA_GRPC_TOKEN` in the API Secret. To expose gRPC to other clusters, configure access controls and HTTP/2 at the entry point.
- **[Arara Admin](admin.md)** serves the dashboard at `/admin` with Keycloak authentication. Store the Prometheus scrape token in the Secret. Keep the admin and metrics routes off the public Ingress.

## Auditing and developer portal

To enable auditing and the portal, merge these options into the chart values before rendering the `plan` and `migrate` Jobs.

```yaml
audit:
  enabled: true
settings:
  ARARA_PORTAL: "1"
```

The chart passes `ARARA_AUDIT=1` to both Jobs and the server. Set `ARARA_AUDIT_KEY` in the runtime Secret to at least 32 random bytes. Use the same value across replicas. Only the server needs this key. Keep it out of the values file.

The `ARARA_PORTAL` option enables `/portal` on the server only. The portal publishes the OpenAPI contract and, with `ARARA_GRAPHQL: "1"`, the GraphQL SDL. Anyone who can reach the route can read these documents. Review your Ingress before exposing them.

## Sagas, events, and GraphQL

Enable the relevant options for [distributed sagas](saga.md) and [CQRS and event sourcing](cqrs.md) before planning the migration. All replicas use the same write database for the SQL journal. If you specify a saga schema, create it first. Make sure the migration and runtime accounts resolve the same database objects. The chart rejects configurations that combine the SQL journal with a SQLite PVC.

```yaml
saga:
  sql: true
  schema: saga_shared
eventStore:
  enabled: true
settings:
  ARARA_GRAPHQL: "1"
  ARARA_FLAGS: '{"estoque":true}'
  ARARA_SERVICES: estoque=https://estoque.example.org
  ARARA_RESILIENCE: '{"estoque":{"attempts":2,"max_concurrent":32}}'
  ARARA_ADMIN: "1"
  ARARA_ADMIN_CLUSTER: "1"
  ARARA_ADMIN_CLUSTER_PREFIX: loja-prod
```

- [GraphQL](graphql.md) accepts queries at `POST /graphql`. To allow access through Ingress, add the path explicitly after configuring authorization.
- The feature flags and resilience policies are JSON strings in `settings`. Use only public rules and store sensitive data in Secrets. After changing environment variables, verify that every Pod has picked up the change.
- Multi-instance [Admin](admin.md) requires `ARARA_REDIS_URL` in the runtime Secret. Use one prefix per environment. The chart sets `ARARA_INSTANCE_ID` to the Pod name through the Downward API.
- For [service mesh and mTLS](mesh.md), enable the Istio profile and configure the ServiceAccount and allowed principals. The API also supports gRPC client certificates and an outbound HTTPS identity with or without a mesh.

## Availability and isolation

The default profile creates two replicas, a ClusterIP Service on port 3000, and a PodDisruptionBudget that allows one voluntary disruption. A rolling update can add one replica and keeps existing replicas running until the new one is ready. The 60-second shutdown grace period includes five seconds before SIGTERM. If you replace the image, keep `/bin/sleep` available or adjust the `preStop` hook.

```yaml
autoscaling:
  enabled: true
  minReplicas: 2
  maxReplicas: 6
  targetCPU: 70
ingress:
  enabled: true
  className: nginx
  host: loja.example.org
  tlsSecret: loja-web-tls
  paths: [/gateway, /produtos]
networkPolicy:
  enabled: true
  allowedNamespaces: [ingress-nginx, operacoes]
```

The HPA requires cluster CPU metrics. Measure application usage before tuning resource requests and limits. Size the database pool for the peak replica count. The chart omits `spec.replicas` when the HPA is active.

Ingress forwards only the configured prefixes and requires a certificate. Check the controller's HTTP-to-HTTPS redirect policy and connection limits. [SSE and WebSocket](realtime.md) tickets require session affinity on the initial connection. The optional NetworkPolicy limits inbound traffic by namespace and requires a compatible network plugin. Outbound traffic remains unrestricted. Require API authentication even on internal networks.

For a saga with a SQLite journal, use **one replica**, disable the HPA, and provide a dedicated PVC that supports file locking. The chart mounts the volume at `/var/lib/arara`, sets `ARARA_SAGA_PATH`, selects the `Recreate` strategy, and omits the PDB. Grant UID 10001 write access. This profile incurs downtime during updates. Never share the file between processes in different replicas.

```yaml
replicaCount: 1
autoscaling:
  enabled: false
saga:
  existingClaim: loja-diario
```

## Validate locally

From the framework repository root, run `bash deploy/check.sh` with Helm, Python 3, and kubeconform on your `PATH` and PyYAML installed. The script compares the three native manifests with the chart, checks each profile's resources and Secrets, and rejects incompatible combinations. By default, kubeconform loads strict Kubernetes 1.32.0 schemas. Set `KUBE_VERSION` to target a different version. For local schemas, set `KUBE_SCHEMA_LOCATION` to a path template supported by kubeconform.

The script checks selectors, identities, ports, and settings for both Istio profiles. Kubeconform checks only native Kubernetes resources. To validate the Istio resources against their schemas, install Python's `jsonschema` package and point `ISTIO_CRD_FILE` at `crd-all.gen.yaml` from your Istio installation. Set `ISTIOCTL` to the executable path to run local Istio analysis.

```sh
ISTIOCTL="$(command -v istioctl)" ISTIO_CRD_FILE=/caminho/crd-all.gen.yaml bash deploy/check.sh
```

Local tests used Helm 3.18.6, kubeconform 0.7.0, and version 1.27.3 of the Istio CRDs and istioctl. During deployment, verify the objects in the target cluster, including admission controllers, network policies, ports, permissions, images, and volumes.
