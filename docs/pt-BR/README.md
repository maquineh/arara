# Documentação do Arara

[English](../README.md) · **Português (Brasil)** · [Documentação on-line](https://maquineh.github.io/arara/pt-BR/) · [Página do projeto](../../README.pt-BR.md)

## Por onde começar

| Quero… | Guias recomendados |
| --- | --- |
| Experimentar o Arara sem banco | Execute o [exemplo HTTP](../../examples/hello.rs) ou explore o [portal do desenvolvedor](portal.md) |
| Criar uma API de produtos | [Gere o projeto](cli.md), [configure o banco](bancos.md) e [exporte o SDK TypeScript](sdk.md) |
| Trabalhar com tabelas existentes | [Gere modelos](gerador.md), [consulte relações](relacionamentos.md) e [revise migrations](migrations.md) |
| Preparar a implantação | Confira as [permissões](keycloak.md), os [segredos](vault.md), a [auditoria](audit.md) e os [testes da versão](validacao.md) |

Os exemplos mantêm os identificadores dos programas executáveis. Para comparar com a API que usa nomes de campos em inglês, consulte o [passo a passo em inglês](../../README.md#generate-a-product-api).

## Crie uma API web

- [CLI do Arara](cli.md)
- [Arara dev](dev.md)
- [Injeção de dependências, controllers e serviços](controllers.md)
- [Controllers e rotas com macros](macros.md)
- [Validação de DTOs](validation.md)
- [Swagger UI e OpenAPI](swagger.md)
- [GraphQL](graphql.md)
- [SDKs TypeScript do Arara 1.0](sdk.md)
- [Portal do desenvolvedor](portal.md)
- [WebSocket e Server-Sent Events](realtime.md)

## Autenticação e controle de acesso

- [Configurar a autenticação](login.md)
- [Vínculos de identidade no PostgreSQL e no Oracle](identidades-sql.md)
- [OpenID Authentication 2.0 em ambiente fechado](openid2.md)
- [RBAC com Keycloak](keycloak.md)
- [Multi-tenancy por schema](tenants.md)
- [Auditoria de acessos e de alterações](audit.md)
- [HashiCorp Vault](vault.md)

## Configuração do banco e migrations

- [PostgreSQL e Oracle](bancos.md)
- [Arara ORM 0.4.x](orm.md)
- [Arara ORM com Oracle](oracle-orm.md)
- [Gerar um modelo a partir do banco](gerador.md)
- [Migrations do Arara ORM](migrations.md)
- [AutoMigrate](automigrate.md)
- [Schema por locatário e paginação](schema.md)
- [UUID e JSON no Arara ORM 0.4](tipos.md)

## Modelos e transações

- [Relacionamentos no Arara ORM](relacionamentos.md)
- [Relacionamentos aninhados](preload.md)
- [JOINs e subconsultas](joins.md)
- [Exclusão lógica e hooks](ciclo.md)
- [Escritas em lote](lotes.md)
- [Persistência em cascata](cascata.md)
- [Transações aninhadas com savepoints](savepoints.md)
- [Catálogo de produtos com Arara ORM](catalogo.md)
- [Estoque com Arara e Arara ORM](api-orm.md)

## Comunicação entre serviços

- [API Gateway](gateway.md)
- [gRPC no Arara](grpc.md)
- [Descoberta de serviços e circuit breaker](discovery.md)
- [Feature flags e resiliência](policies.md)
- [Cache Redis](redis.md)
- [Limite distribuído de requisições](rate-limit.md)

## Jobs, eventos e consistência

- [Jobs com RabbitMQ](jobs.md)
- [Cron em UTC](cron.md)
- [Event Bus distribuído](events.md)
- [Event Bus persistente com Kafka ou RabbitMQ](durable.md)
- [Transactional Outbox](outbox.md)
- [Saga com compensação e retomada](saga.md)
- [CQRS e Event Sourcing](cqrs.md)

## Implantação e monitoramento

- [Dockerfile e Compose gerados](docker.md)
- [Kubernetes e Helm](kubernetes.md)
- [Arara Operator](operator.md)
- [Service Mesh e mTLS](mesh.md)
- [Arara Admin](admin.md)
- [Observabilidade HTTP](observability.md)
- [Telemetria de operações SQL](telemetria.md)

## Testes e versões

- [Teste de ponta a ponta da CLI](testes-api.md)
- [Benchmarks e carga HTTP](performance.md)
- [Carga da API gerada](carga-integrada.md)
- [Homologação no Oracle Database 19c](oracle19c.md)
- [Validação do Arara 1.0.0](validacao.md)
- [API estável da série 1.x](estabilidade.md)
- [Distribuição da v1.0.0](publicacao.md)
