# Arara Operator

**English** · [Português (Brasil)](pt-BR/operator.md) · [All guides](README.md)

The [arara-operator](../operator) binary maintains a Deployment and an internal HTTP Service for each `AraraApplication` in its namespace. Version 1.0.0 of the binary uses the experimental `arara.dev/v1alpha1` API. The resource declares the desired state of an Arara-generated application. The operator runs only `/usr/local/bin/api serve`. Your team controls database migrations separately.

## Prerequisites

Choose an existing namespace dedicated to a trusted team. Install the [CRD](../operator/crd.yaml) once per cluster and one [controller](../operator/operator.yaml) per namespace. Grant permission to create or edit `AraraApplication` resources only to users who can already deploy images and consume Secrets in that namespace. The image selected by the resource author receives the runtime Secret. Use admission policies to restrict image registries and Secret references as needed.

The Role allows the controller to list applications, write to the `status` subresource, and get, create, and patch Deployments and Services. It grants no direct access to Secrets or Jobs and no permission to delete resources. The controller uses the CA certificate and token projected into its Pod for the `arara-operator` service account. It reads the token on every request and needs outbound HTTPS access to `kubernetes.default.svc`. The API Pod uses the `default` account with automatic token mounting disabled.

1. Build and publish the [application image](docker.md) with the `platform` feature. Use the same image in the Jobs and the application resource. Prefer an immutable image digest.
2. Populate `loja-runtime` with environment variables for a database account with read, DML, and metadata query privileges. For `audit: true`, add `ARARA_AUDIT_KEY` with at least 32 random bytes. Use the same value across replicas. Reserve `loja-ddl` for migration credentials. The Secret names must differ.
3. Adapt the [example](../operator/example.yaml) to your resource names, image, and realm. The application name accepts up to 57 lowercase letters, digits, and hyphens. Start and end it with a letter or digit. Use a canonical HTTPS issuer URL without a trailing slash.
4. Run `plan`, review the SQL, then run `migrate` as described in the [Job instructions](kubernetes.md#review-and-install-with-helm). Use the same image, schemas, and tenants in both Jobs and the server. Verify the runtime account's grants before installing the application. Leave the API resources to the operator. A Helm release that installs the API under the same name will cause a conflict.

| `spec` field | Effect |
| --- | --- |
| `image`, `replicas` | API image and replica count, from 1 to 1,000 with a default of 2 |
| `runtimeSecret` | The only Secret the API imports through `envFrom` |
| `migrationSecret` | Name used to verify separation of credentials. The operator never reads or mounts this Secret |
| `databaseFilesSecret` | Optional, separate Secret mounted read-only at `/etc/arara/db`. For a private PostgreSQL CA or Oracle Net files, set `ARARA_POSTGRES_CA` or `TNS_ADMIN` in the runtime Secret |
| `keycloak.issuer`, `keycloak.audience`, `keycloak.clientId` | Public Keycloak settings. Unauthenticated mode stays disabled |
| `audit`, `eventStore` | Set `ARARA_AUDIT` and `ARARA_EVENT_STORE`. Both default to off. Repeat the planning and migration steps before enabling features that require new tables |
| `portal`, `graphql` | Enable `/portal` and `POST /graphql`. Both default to off. Anyone with access to the portal can read the API contracts |

Use these Helm values to render the Jobs for the example. Replace the registry path with the one in `spec.image`.

```yaml
image:
  repository: registry.example.org/equipe/loja
  tag: "1.0.0"
existingSecret: loja-runtime
migrationSecret: loja-ddl
audit:
  enabled: true
eventStore:
  enabled: true
```

## Install and verify

Run the commands from the repository root. Replace the example registry in `operator/operator.yaml` and the `image` variable with your approved destination. Check the kubectl context before installing. Installing a CRD requires cluster-level permissions.

```sh
ns=aplicacoes
image=registry.example.org/equipe/arara-operator:1.0.0
docker build -t "$image" operator
docker push "$image"
kubectl apply -f operator/crd.yaml
kubectl wait --for=condition=Established crd/araraapplications.arara.dev --timeout=90s
kubectl -n "$ns" apply -f operator/operator.yaml
kubectl -n "$ns" rollout status deployment/operator-arara --timeout=3m
kubectl -n "$ns" apply --dry-run=server -f operator/example.yaml
kubectl -n "$ns" apply -f operator/example.yaml
kubectl -n "$ns" wait --for=condition=Ready araraapp/loja --timeout=10m
kubectl -n "$ns" get araraapp/loja
kubectl -n "$ns" port-forward service/arara-loja 3000:3000
```

In another terminal, run `curl -fsS http://127.0.0.1:3000/health/ready`. When checking an update, verify that `status.observedGeneration` matches `metadata.generation` and that the `Ready` condition is true for that generation. Readiness requires the Deployment controller to have observed the current revision and all desired replicas to be up to date, ready, and available.

## Reconciliation and troubleshooting

The controller lists applications in pages of 100 and waits ten seconds between scans. If listing fails, the delay increases up to two minutes. On every pass, it checks `ownerReferences` on both resources before writing. The selector also includes the application's UID. An orphan, a resource from a Helm release, or a resource from a previous application with the same name triggers `OwnershipConflict`. The operator leaves those resources untouched.

The controller recreates missing resources and restores managed fields such as the image, arguments, replica count, probes, and ports. It preserves the assigned Service IP and rollout annotations. Each JSON Patch checks the UID and `resourceVersion` from the previous read. The next pass reevaluates concurrent changes. Avoid using an HPA or other controllers that change the replica count or replace the Pod template's container list.

| State or reason | What to check |
| --- | --- |
| `Progressing` | Run `kubectl describe deployment arara-loja` and inspect Pod events in the application's namespace |
| `ProgressDeadlineExceeded` | Check image access, database availability, migrations, keys, and probes |
| `OwnershipConflict` or `ImmutableSelector` | Inspect the owner's UID and selectors. Choose an unused name or resolve the collision with the owner |
| `InvalidSpec` | Check the image, distinct Secret names, and public Keycloak settings |
| `ApiError403`, `ApiError409`, or `ApiError422` | Check RBAC, concurrent changes, and admission policies. Logs omit API error response bodies |

To update the application, edit and reapply the resource. After changing a Secret used for environment variables, run `kubectl -n "$ns" rollout restart deployment/arara-loja`.

To remove the application, run `kubectl -n "$ns" delete araraapp loja`. Kubernetes garbage-collects the dependent resources. Secrets and database contents remain in place. Keep the CRD installed while applications in other namespaces still use it.

## Local tests

The package has its own workspace and lockfile. The integration test simulates the Kubernetes API over local TCP. It covers pagination, creation, idempotence, availability, drift correction, concurrent updates, deletion, and ownership conflicts. It runs without a kubeconfig. To check the generated resources with `kubeconform` as well, provide a local directory containing `deployment-apps-v1.json` and `service-v1.json` in standalone strict format.

```sh
cd operator
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
KUBE_SCHEMA_DIR=/caminho/schemas cargo test --locked validate_children -- --ignored
```

The simulation does not exercise cluster admission policies, scheduling, garbage collection, or TLS authentication. Verify the installation in the target environment using the steps above.
