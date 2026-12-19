# Arara documentation

**English** · [Português (Brasil)](pt-BR/README.md) · [Online documentation](https://maquineh.github.io/arara/) · [Project home](../README.md)

## Where to start

| I want to… | Follow these guides |
| --- | --- |
| Try Arara without a database | Run the [HTTP example](../examples/hello.rs) or explore the [developer portal](portal.md) |
| Build a product API | [Generate a project](cli.md), [configure a database](bancos.md) and [export a TypeScript SDK](sdk.md) |
| Work with an existing schema | [Generate models](gerador.md), [query relationships](relacionamentos.md) and [review migrations](migrations.md) |
| Prepare for deployment | Review [access control](keycloak.md), [secrets](vault.md), [auditing](audit.md) and [release checks](validacao.md) |

Examples use the identifiers and output of the runnable programs. In the sample store (`loja`), `produto` means product, `nome` means name, `preco` means price and `ativo` means active. The CLI creates the same API with English identifiers when you use them in the generator. See the [English walkthrough](../README.md#generate-a-product-api).

## Build a web API

- [Arara CLI](cli.md)
- [Arara dev](dev.md)
- [Dependency injection, controllers, and services](controllers.md)
- [Controller and route macros](macros.md)
- [DTO validation](validation.md)
- [Swagger UI and OpenAPI](swagger.md)
- [GraphQL](graphql.md)
- [TypeScript SDKs for Arara 1.0](sdk.md)
- [Developer portal](portal.md)
- [WebSockets and Server-Sent Events](realtime.md)

## Authentication and access control

- [Configure authentication](login.md)
- [Identity links in PostgreSQL and Oracle](identidades-sql.md)
- [OpenID Authentication 2.0 in a controlled environment](openid2.md)
- [Role-based access control with Keycloak](keycloak.md)
- [Schema-based multi-tenancy](tenants.md)
- [Auditing access and changes](audit.md)
- [HashiCorp Vault](vault.md)

## Database setup and migrations

- [PostgreSQL and Oracle](bancos.md)
- [Arara ORM 0.4.x](orm.md)
- [Arara ORM with Oracle](oracle-orm.md)
- [Generate a Rust model from an existing table](gerador.md)
- [Arara ORM migrations](migrations.md)
- [AutoMigrate](automigrate.md)
- [Per-tenant schemas and pagination](schema.md)
- [UUID and JSON in Arara ORM 0.4](tipos.md)

## Models and transactions

- [Relationships in Arara ORM](relacionamentos.md)
- [Nested relationships](preload.md)
- [Joins and subqueries](joins.md)
- [Soft deletes and hooks](ciclo.md)
- [Batch writes](lotes.md)
- [Cascading writes](cascata.md)
- [Nested transactions with savepoints](savepoints.md)
- [Product catalog with Arara ORM](catalogo.md)
- [Inventory management with Arara and Arara ORM](api-orm.md)

## Service communication

- [API Gateway](gateway.md)
- [gRPC in Arara](grpc.md)
- [Service discovery and circuit breakers](discovery.md)
- [Feature flags and resilience](policies.md)
- [Redis cache](redis.md)
- [Distributed rate limiting](rate-limit.md)

## Jobs, events and consistency

- [RabbitMQ jobs](jobs.md)
- [Cron schedules in UTC](cron.md)
- [Distributed event bus](events.md)
- [Persistent event bus with Kafka or RabbitMQ](durable.md)
- [Transactional outbox](outbox.md)
- [Saga compensation and recovery](saga.md)
- [CQRS and event sourcing](cqrs.md)

## Deployment and monitoring

- [Generated Dockerfile and Compose configuration](docker.md)
- [Kubernetes and Helm](kubernetes.md)
- [Arara Operator](operator.md)
- [Service mesh and mTLS](mesh.md)
- [Arara Admin](admin.md)
- [HTTP observability](observability.md)
- [SQL operation telemetry](telemetria.md)

## Testing and releases

- [End-to-end CLI tests](testes-api.md)
- [Benchmarks and HTTP load testing](performance.md)
- [Load testing the generated API](carga-integrada.md)
- [Validate Arara against Oracle Database 19c](oracle19c.md)
- [Arara 1.0.0 validation](validacao.md)
- [API compatibility in Arara 1.x](estabilidade.md)
- [Distributing Arara 1.0.0](publicacao.md)
