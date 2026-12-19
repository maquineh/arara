# Generated Dockerfile and Compose configuration

**English** · [Português (Brasil)](pt-BR/docker.md) · [All guides](README.md)

Each project created by `arara new` includes a two-stage `Dockerfile`, `.dockerignore`, `compose.yaml`, a jobs example, and instructions for the selected database. You can generate a project without Docker. To build the image, use Docker with BuildKit and Compose 2.17 or later with support for additional build contexts.

## Run a PostgreSQL application in development

Install the CLI and start in the Arara repository root. Point the build context at your local checkout. The example creates the application directory alongside the framework.

```sh
export ARARA_CONTEXT="$PWD"
cd ..
arara new loja
cd loja
arara generate crud produto nome:string:max=120 preco:i64:min=0 ativo:bool
```

Follow the instructions in the generated `README.md` to create an `.env` file with restricted permissions and random hexadecimal credentials. Set `ARARA_KEYCLOAK_ISSUER` to the exact HTTPS URL of the realm. The API container must be able to reach it. Configure the audience and [Keycloak](keycloak.md) roles for the `loja` client. For browser connections to the event stream, set `ARARA_STREAM_ORIGIN` to the exact origin of the page. See [WebSocket and SSE](realtime.md).

```sh
docker compose --profile jobs config --quiet
docker compose --profile jobs build
docker compose run --rm api plan
```

The `--quiet` option validates the configuration without printing interpolated credentials. Review the plan and apply the changes to a disposable database. A separate command creates the schema before the API starts.

```sh
docker compose run --rm api migrate
docker compose --profile jobs up -d
curl -fsS http://127.0.0.1:3000/openapi.json
docker compose --profile jobs run --rm worker publish acme 123
docker compose --profile jobs logs worker
```

| Service | Purpose and configuration |
| --- | --- |
| `api` | Runs the Rust binary as UID 10001 with no Linux capabilities and a read-only filesystem. The host listens on `127.0.0.1:3000`. Set `ARARA_PORT` to change the port |
| `postgres` | PostgreSQL 17 with a data volume and Unix socket. TCP is disabled. `docker/init.sql` creates a dedicated API account with permission to create tables in `public` and no superuser privileges |
| `redis` | Authenticated Redis with a volume. Backs the [cache](redis.md) and [window-based rate limiter](rate-limit.md), configured for 60 requests in 60 seconds |
| `rabbitmq` | Message broker with a stable hostname and a data volume. Included in the `jobs` and `events` profiles |
| `worker` | Runs the `examples/jobs.rs` consumer in the `jobs` profile. Waits for the broker to pass its health check before starting |

To enable two new tenants, add `ARARA_TENANTS=acme:loja_a,bravo:loja_b` to `.env`, start PostgreSQL, and create the schemas before running `plan`. In this example, only the administrator creates schemas. The API account owns them.

```sh
docker compose up -d --wait postgres
docker compose exec -T postgres sh -ec 'PGPASSWORD="$POSTGRES_PASSWORD" psql -v ON_ERROR_STOP=1 -U postgres -d arara' <<'SQL'
CREATE SCHEMA loja_a AUTHORIZATION arara;
CREATE SCHEMA loja_b AUTHORIZATION arara;
SQL
```

Enabling tenants leaves existing records in `public`. Plan how to move the data and authorize clients before changing the service.

## CRUD events with RabbitMQ

After building the image and preparing `.env`, export the following settings and keep them in effect throughout the procedure. The `events` profile starts RabbitMQ without the jobs worker. For an existing database, schedule a pause in writes while updating the schema and replicas.

```sh
export ARARA_DURABLE_BACKEND=rabbitmq ARARA_OUTBOX=1
export ARARA_DURABLE_PREFIX=loja-dev ARARA_DURABLE_GROUPS=default
docker compose --profile events config --quiet
docker compose --profile events up -d --wait rabbitmq
docker compose run --rm api plan
```

Review the tables and index in the plan. Apply the SQL to a development database and start the API.

```sh
docker compose run --rm api migrate
docker compose --profile events up -d
curl -i http://127.0.0.1:3000/health/ready
```

For Kafka, configure an external broker as described in the [events guide](durable.md) and omit the `events` profile. Compose forwards gateway and Admin settings, including `ARARA_GATEWAY_ROUTES` and `ARARA_ADMIN`. The API has a 60-second shutdown grace period.

## Enable platform features

Compose passes `ARARA_PORTAL`, `ARARA_AUDIT`, and `ARARA_AUDIT_KEY` to the `api` service. Auditing requires schema preparation with `ARARA_AUDIT=1`.

To use [Vault](vault.md), add a Compose override that mounts the CA and token files with read access for UID 10001. Configure their paths inside the container, the Vault address, the mount, and the KV path. The API binary runs the Vault bootstrap process. Local PostgreSQL, Redis, and RabbitMQ still need their own credentials to start.

To test the shared saga journal and event store in the API database, set `ARARA_SAGA_SQL=1` and `ARARA_EVENT_STORE=1` before `plan` and `migrate`. Keep both settings when starting the API. Compose also forwards `ARARA_GRAPHQL`, `ARARA_ADMIN_CLUSTER`, `ARARA_ADMIN_CLUSTER_PREFIX`, `ARARA_INSTANCE_ID`, `ARARA_FLAGS`, and `ARARA_RESILIENCE`. See the [policy guide](policies.md) for sample JSON configurations. To enable [mTLS](mesh.md), mount the directories read-only and configure their paths inside the container.

## Add gRPC and a SQLite saga journal

The base Compose configuration publishes only HTTP. To enable gRPC and sagas, save the example as `compose.override.yaml` next to `compose.yaml`. Set `TLS_DIR` to a directory containing a PEM certificate and key readable by UID 10001. Set `SAGA_DIR` to a persistent directory writable by the same UID. Both directories must exist outside the source tree. Set `ARARA_GRPC_TOKEN` to a unique random secret. Use a certificate that matches the address clients connect to.

```yaml
services:
  api:
    ports:
      - "127.0.0.1:50051:50051"
    environment:
      ARARA_GRPC_BIND: "0.0.0.0:50051"
      ARARA_GRPC_TOKEN: "${ARARA_GRPC_TOKEN:?set the gRPC token}"
      ARARA_GRPC_CERT: /etc/arara/grpc/tls.crt
      ARARA_GRPC_KEY: /etc/arara/grpc/tls.key
      ARARA_SAGA_PATH: /var/lib/arara/sagas.sqlite
    volumes:
      - "${TLS_DIR:?configure TLS_DIR}:/etc/arara/grpc:ro"
      - "${SAGA_DIR:?configure SAGA_DIR}:/var/lib/arara"
```

Validate the configuration with `docker compose config --quiet` and restart with `docker compose up -d`. Use one replica per journal. See the [Kubernetes and Helm guide](kubernetes.md) for a TLS Secret and persistent volume setup.

## Build with a local or Git context

Compose uses the project directory as the primary build context. The second context, `framework`, points to `ARARA_CONTEXT`, which defaults to `../arara`. The Dockerfile copies the necessary framework manifests and code, then adjusts the Rust dependency inside the build stage. The host checkout stays intact.

Projects generated with `--git` also use the local checkout for Docker builds. Check out the same `v1.0.0` tag to keep both environments in sync. The build runs without GitHub credentials.

To build outside Compose, set `ARARA_CONTEXT` and run the following command from the application directory.

```sh
docker buildx build --load --build-context framework="$ARARA_CONTEXT" -t loja:dev .
```

If you add a new kind of input file, such as an HTML template or `build.rs`, you may need to update `.dockerignore`. Use only trusted sources in the framework context. Keep secrets out of the code. For production, pin images by digest, retain the project lockfile, separate migration credentials from runtime credentials, and use your environment's secret management system.

## Oracle variant

`arara new estoque --db oracle` generates a configuration for an [external Oracle database](bancos.md). The image includes the required system libraries. On the host, unpack the Linux Instant Client Basic package for the image architecture into `OCI_DIR`. Place Oracle Net files and the wallet, if needed, in `ORA_NET_DIR`.

Compose mounts both directories read-only at `/opt/oracle/instantclient` and `/opt/oracle/network`, respectively. Grant UID 10001 read access. Use TCPS for `ARARA_ORACLE_DSN` and set `ARARA_ORACLE_USER` and `ARARA_ORACLE_PASSWORD`. Check the plan before executing DDL.

## Shut down and repeat validation

`docker compose --profile jobs down` preserves the volumes. Keep the credentials for the next startup. Editing the environment file alone leaves the credentials of existing accounts unchanged.

The CLI test suite checks generation for both database variants. With the standalone Compose binary, you can also validate interpolation without starting services. Run these commands from the Arara repository root.

```sh
cargo test --locked -p arara-cli --test deploy
ARARA_COMPOSE_BIN=/caminho/docker-compose cargo test --locked -p arara-cli --test deploy -- --ignored
```

See Docker's configuration references for [additional contexts](https://docs.docker.com/reference/compose-file/build/#additional_contexts) and [service dependencies](https://docs.docker.com/reference/compose-file/services/#depends_on).
