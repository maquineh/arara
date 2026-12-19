# Validação do Arara 1.0.0

[English](../validacao.md) · **Português (Brasil)** · [Todos os guias](README.md)

**310 testes Rust passaram no workspace principal e 7 no Operator.** Na suíte principal, 268 passaram localmente e 42 em execuções de integração. Os outros 21 exigem [Oracle 19c e OCI](oracle19c.md). O driver, os contratos Oracle, a sonda e uma API com esse driver compilaram. Não houve conexão a uma instância Oracle. A contagem exclui repetições sob outras features.

| Integração | Resultado |
| --- | --- |
| PostgreSQL 17.12 com TLS | 29 testes, incluindo isolamento de auditoria por tenant e rollback quando a gravação da trilha falha |
| Redis, RabbitMQ e Kafka | 8, 2 e 1 testes. O cenário de jobs também foi repetido com TLS |
| OIDC e Compose | 1 teste de descoberta dos quatro emissores e 1 de configuração para ambos os drivers |
| Aplicação gerada | 202 verificações HTTP com Keycloak 26.4.2, incluindo equivalência entre portal e exportação offline. Entregas locais via WS e SSE e entre duas instâncias com Redis |
| [SDKs](sdk.md) | TypeScript 5.9.3 em modo estrito e Node.js 24. CRUD e leitura GraphQL por HTTP com PostgreSQL. Mutações GraphQL e SSE com Fetch simulado |
| [Vault](vault.md) | Vault 1.20.4 local com TLS e KV v2, token restrito, migração, POST, GET, auditoria e métricas. Login por Kubernetes com resposta simulada |
| [Portal](portal.md) | Chromium em 320, 390, 860 e 1420 px. Busca, cópia e navegação, download dos contratos e consulta GraphQL |
| [Operator](operator.md) | 7 testes com API Kubernetes simulada e validação dos recursos por kubeconform |
| Helm e mTLS | 26 recursos válidos, quatro políticas Istio e testes de cliente e servidor com certificados em HTTP e gRPC |
| [Carga](carga-integrada.md) | 18.432 chamadas medidas sem falhas, 4.816 gravações correlacionadas com a trilha SQL. Rodadas curtas em loopback |
| [Distribuição](publicacao.md) | 6 pacotes verificados por Cargo e consumidos em aplicação isolada. Simulação do envio ao crates.io concluída. Publicação pública pendente de credencial |

Use `cargo test --locked --workspace --all-features` e `cargo test --locked --manifest-path operator/Cargo.toml` como ponto de partida. O [guia do Operator](operator.md) explica a validação adicional com kubeconform. O [roteiro da API](testes-api.md) descreve os serviços externos. Passaram também Rustfmt, Clippy com erros para avisos, Rustdoc e os projetos gerados com três recursos para os dois drivers. Não houve implantação em um cluster Kubernetes, execução da malha em cluster ou construção de imagem com Docker.

## Histórico da v0.9.0

**290 testes Rust distintos passaram** em Linux com Rust 1.98. Dos 310 testes do workspace, 249 rodaram com todas as features na suíte local e 41 em rodadas de integração externa. Os 20 testes que faltam exigem Oracle Client e uma instância Oracle de teste. As repetições com configurações diferentes não aumentam os totais.

| Execução | Aprovações | Cobertura |
| --- | ---: | --- |
| Workspace local | 249 | Inclui GraphQL, flags, resiliência, validações de SQL, painel e geração de projetos |
| PostgreSQL 17.12 com TLS | 28 | Inclui reservas distribuídas, rejeição de gravações atrasadas, conflitos de versão, projeções, replay e integração atômica com a Outbox |
| Redis | 8 | Inclui presença das réplicas, média ponderada, separação por aplicação e expiração |
| RabbitMQ | 2 | Jobs, publicação persistente, grupos, reentrega e tratamento de falhas |
| Kafka | 1 | Grupos, persistência, retomada de entrega e isolamento de falhas |
| Descoberta OIDC | 1 | Google, GitLab.com e ambientes de homologação e produção do gov.br |
| Compose | 1 | Validação das configurações geradas para os dois bancos |

## Contratos da API e operação

O [roteiro da API](testes-api.md) realizou **199 verificações HTTP** usando PostgreSQL, Keycloak 26.4.2, Redis e RabbitMQ locais. Foram 48 verificações de CRUD, 14 de Admin e telemetria, 18 de gateway, 37 de isolamento e cota, 13 de GraphQL e 69 de operação integrada. WebSocket e SSE entregaram 12 notificações e duas réplicas entregaram as dez notificações esperadas via Redis Pub/Sub.

- A consulta GraphQL com um campo permitido e um proibido retornou os dados permitidos, `null` no outro campo e erro com código 403. Os testes também verificaram audiência incorreta, troca de tenant, paginação, aliases, limites e recusa de mutations automáticas.
- Em PostgreSQL, dois pools disputaram a mesma Saga. O teste cobriu expiração da reserva, recusa de uma gravação atrasada e retomada com compensação. O teste da aplicação gerada confirmou o estado do diário SQL em processos distintos.
- A projeção CQRS foi reconstruída a partir de 257 eventos. Os testes incluíram concorrência, lacuna no histórico e rollback da gravação conjunta de eventos e Outbox.
- A aplicação gerada executou três réplicas do Admin com consultas autenticadas. O Chromium 158 verificou os filtros, o controle de acesso, o reenvio da Outbox e a interface em quatro larguras. A [captura do catálogo](../instancias.png) corresponde a outra execução local com quatro processos.
- O cliente Python verificou gRPC com TLS e mTLS. O teste HTTPS de Discovery e Gateway fez duas leituras com certificado e verificou sete cenários de recusa. Consulte o [roteiro de mTLS](mesh.md).
- A verificação do chart executou quatro perfis de lint estrito e validou 26 recursos contra schemas Kubernetes 1.32. As quatro políticas nos dois perfis da malha passaram nos schemas de CRDs do Istio 1.27.3. As verificações com `istioctl validate` e `istioctl analyze --use-kube=false` foram locais.
- Passaram a formatação, o Clippy e a documentação com avisos tratados como erros. Os projetos gerados com drivers PostgreSQL e Oracle receberam três recursos e compilaram com os exemplos. Ambos passaram também em `cargo check --no-default-features`.

## Desempenho e limites

Foram 450 mil operações no benchmark em memória e 90 mil requisições HTTP medidas em loopback, sem erros. Com oito clientes, a mediana da vazão foi de 13.544 respostas válidas por segundo. A mediana do p95 das três rodadas foi de 0,807 ms. O [guia de desempenho](performance.md) inclui os resultados brutos, comandos e limites para CI.

A carga usou um catálogo em memória, sem TLS, autenticação ou banco. O gerador e o servidor dividiram uma máquina de desenvolvimento. Os resultados não estimam a capacidade de produção. Não houve construção de imagens em daemon Docker, implantação em Kubernetes ou teste de tráfego em uma malha Istio ativa. As migrations e os fluxos distribuídos ainda precisam de execução em Oracle real.

## Histórico da v0.8.0

**258 testes Rust distintos passaram** em Linux com Rust 1.98. O workspace tem 276 testes, dos quais 53 são de integração externa. Além dos 223 testes da execução padrão com todas as features, passaram 35 testes externos. Os 18 restantes exigem Oracle Client e um banco Oracle de teste.

| Execução | Aprovações | Cobertura |
| --- | ---: | --- |
| Workspace com todas as features | 223 | Inclui gateway, gRPC, diário de sagas, SQL da Outbox, painel e geração de projetos |
| PostgreSQL 17.12 com TLS | 23 | ORM, schemas, concorrência, rollback da Outbox e deduplicação transacional |
| Redis | 7 | Cache, limites, descoberta, Cron e distribuição em tempo real |
| RabbitMQ 4.0.5 | 2 | Jobs e barramento persistente, incluindo repetição com TLS |
| Kafka 4.3.2 | 1 | Persistência, reentrega, grupos e isolamento das falhas |
| Descoberta OIDC | 1 | Metadados e chaves de Google, GitLab.com e ambientes de homologação e produção do gov.br |
| Docker Compose | 1 | Configuração das variantes PostgreSQL e Oracle com os perfis de eventos e jobs |

### Testes complementares

- A API gerada, com Keycloak 26.4.2, PostgreSQL, Redis e RabbitMQ, passou em **169 verificações HTTP**. Foram 48 de CRUD, 14 de Admin e telemetria, 15 de gateway, 37 de isolamento e limites e 55 de Outbox e Operações. WebSocket e SSE entregaram 12 notificações. Duas réplicas com Redis Pub/Sub entregaram as dez notificações esperadas. Veja o [roteiro](testes-api.md).
- A falha forçada na gravação do evento desfez a gravação do produto. Com o broker indisponível, a pendência sobreviveu ao reinício da API e manteve o ID ao ser publicada. O teste de reenvio simulou o estado de falha definitiva e verificou papéis, confirmação e preservação do ID.
- Kafka e RabbitMQ recuperaram os eventos com o mesmo ID após reiniciar os brokers com seus respectivos dados. O exemplo da Outbox com PostgreSQL produziu dois efeitos de negócio para três entregas, incluindo uma repetição. O exemplo de Saga retomou o processamento em outro processo após interrupção forçada.
- O [cliente Python](../../tests/grpc_tls.py) verificou o serviço Rust por gRPC com TLS. A execução do [Arara Admin](admin.md) no Chromium 158 incluiu 18 chamadas gRPC, filtros, permissões e reenvio em uma aplicação de teste. A interface foi verificada com larguras de 390, 760, 1.024 e 1.420 pixels.
- O [teste de implantação](../../deploy/check.sh) validou 19 recursos contra os schemas do Kubernetes 1.32, comparou os manifestos com o chart, executou quatro perfis de lint estrito do Helm e conferiu a rejeição de 13 configurações inválidas.
- Passaram as verificações de formatação, Clippy e documentação com avisos tratados como erros. Os dois projetos gerados com três CRUDs compilaram com a plataforma e os exemplos. As variantes sem plataforma passaram no `cargo check`. O conjunto de fontes usado no contexto do Dockerfile também compilou localmente.

### Limites

Os testes usaram processos locais. O ambiente não disponibilizou daemon Docker, cluster Kubernetes ou Oracle real. As imagens, a instalação em cluster e a execução das migrations no Oracle precisam de validação nesses ambientes. O suporte a Saga desta versão usa SQLite com um diário por instância. Os testes de recuperação não simulam a perda do volume.

## Histórico da v0.7.0

**226 testes Rust distintos passaram** em Linux com Rust 1.98. O workspace tem 244 testes, incluindo os de integração externa. A primeira rodada executou 196. Das 48 verificações externas, 30 foram executadas em rodadas específicas. As 18 restantes dependem de Oracle Client e de uma instância Oracle de teste.

| Execução | Aprovações | Cobertura |
| --- | ---: | --- |
| Workspace com todas as features | 196 | Inclui macros, Admin, Cron, descoberta, circuitos, publicação, métricas e propagação de contexto entre dois servidores |
| PostgreSQL 17.12 com TLS 1.3 | 20 | Operações do ORM, migrations, schemas, transações e vínculos |
| Redis 7.4.8 | 7 | Cache, limite distribuído, registro, expiração, coordenação do Cron, eventos entre réplicas e reconexão |
| RabbitMQ 4.0.5 | 1 | Confirmação, tentativas e reentrega. A repetição com TLS não soma outro teste |
| Descoberta OIDC | 1 | Metadados e chaves de Google, GitLab.com e dois ambientes do gov.br. A consulta de produção do gov.br passou após ampliar o prazo |
| Docker Compose | 1 | Validação da configuração dos projetos gerados nos dois bancos com o perfil de jobs |

O código passou em `cargo fmt --all --check`, Clippy com `-D warnings`, documentação com avisos tratados como erros e builds com features isoladas. Os projetos da CLI para PostgreSQL e Oracle receberam três recursos, passaram pela verificação dos exemplos e compilaram a API e o worker. O [roteiro de testes de API](testes-api.md) reproduz o fluxo.

### Integrações do servidor

- PostgreSQL, Redis e Keycloak 26.4.2 executaram em processos locais. Foram 48 verificações de CRUD, 37 de isolamento e cota e 14 de painel, autorização e métricas. A inicialização recusou a ativação do painel com autenticação desativada. O perfil de leitura não pôde alterar a agenda.
- WebSocket e SSE entregaram 12 notificações no teste de tickets. Na verificação do Redis Pub/Sub, duas réplicas, dois tenants e quatro assinaturas SSE resultaram nas dez entregas esperadas. Não houve evento duplicado ou enviado ao outro tenant.
- Prometheus 3.13.7 coletou o endpoint protegido. O OpenTelemetry Collector 0.145.0 recebeu 619 spans para 619 requisições. O Grafana OSS 12.4.17 exibiu os oito painéis com dados. O `promtool` e a validação de `telemetry/compose.yaml` passaram.
- O Chromium 158 abriu o [Arara Admin](admin.md) em cinco larguras de 390 a 1.400 pixels. O teste exercitou login inválido e válido, as cinco seções, pausa e retomada do Cron e encerramento da sessão, sem chamadas a origens externas.

A validação de Prometheus, Collector e Grafana usou os arquivos do projeto com caminhos, endereços e portas de teste ajustados para processos locais. O ambiente não tinha daemon Docker. A construção e execução das imagens, o acesso a Oracle real, Redis com TLS e execução em Windows ficam fora dessa validação. O Collector de demonstração não persiste os traces.

## Histórico da v0.6.0

**186 testes Rust distintos passaram** com Rust 1.98 em Linux. O total considera uma única execução de cada teste, mesmo quando repetido com outra configuração. As 18 integrações com Oracle real ainda dependem de Oracle Client e uma instância de testes.

| Execução | Aprovações | Cobertura |
| --- | ---: | --- |
| Workspace com todas as features | 161 | Framework, ORM, geradores, supervisor de desenvolvimento, DI, isolamento de escopos, conexões WebSocket e SSE |
| PostgreSQL 17.12 com TLS 1.3 | 20 | Inclui migração de schemas independentes com o mesmo modelo |
| Redis 7.4.8 | 2 | Cache e 64 solicitações concorrentes de dois clientes para uma cota de oito |
| RabbitMQ 4.0.5 | 1 | ACK, confirmação de publicação, retries, falhas e reentrega. Também repetido com TLS |
| Descoberta OIDC | 1 | Metadados de Google, GitLab.com e dos dois ambientes do gov.br |
| Docker Compose 5.8.1 | 1 | Configuração dos projetos PostgreSQL e Oracle, incluindo o perfil de jobs |

### Aplicações geradas e testes adicionais

A instalação local da CLI e a geração de três recursos foram repetidas para os dois drivers. Ambos os projetos passaram em formatação, Clippy e compilação da API e do exemplo de jobs. O exemplo de controllers respondeu às requisições com os dois valores de nome esperados. O supervisor detectou um erro de compilação, manteve a versão anterior e aplicou a correção no próximo build. O teste de encerramento do supervisor rodou em Linux.

O [roteiro de integração](testes-api.md) usou PostgreSQL, Redis e Keycloak 26.4.2 descartáveis. A aplicação passou nas 48 verificações do contrato da v0.5 e em 37 verificações adicionais com duas réplicas. O mesmo usuário consultou produtos de ID igual em schemas diferentes. Atualizar o primeiro preservou o cache do segundo. A cota foi compartilhada entre as réplicas. A indisponibilidade do Redis com limite obrigatório devolveu 503.

Duas conexões WebSocket e duas SSE receberam, cada uma, os três eventos de gravação do tenant autorizado. Foram verificadas também a recusa de outra origem, a expiração, a impossibilidade de reutilizar o ticket e a ausência de eventos do outro tenant. No Chromium, a demonstração de tempo real atualizou o contador e respondeu ao eco. O Swagger UI carregou apenas recursos locais e devolveu 200 na consulta com Bearer. A especificação da API gerada passou na validação do schema OpenAPI 3.0.

O ambiente não tinha daemon Docker. A validação do Compose não incluiu a construção ou execução das imagens, nem o socket Unix compartilhado do PostgreSQL. O script de inicialização e o acesso com a conta da aplicação foram exercitados via TCP local. Não houve teste com Oracle real, Redis via TLS ou Windows. Na v0.6 o [hub de eventos](realtime.md) funcionava apenas no processo local.

Para repetir, consulte os comandos de [Compose](docker.md), [RabbitMQ](jobs.md), [limite distribuído](rate-limit.md), [Redis](redis.md), [API gerada](testes-api.md) e as seções de verificação local e integração ao final desta página.

## Histórico da v0.5.0

| Execução | Resultado |
| --- | --- |
| Workspace com todas as features | 135 testes locais passaram |
| PostgreSQL 17.12 com TLS 1.3 | 19 testes passaram |
| Redis 7.4.8 | 1 teste de integração passou, incluindo expiração e invalidação concorrente |
| Descoberta OIDC | 1 teste passou para Google, GitLab.com e os ambientes de homologação e produção do gov.br |
| [Aplicação gerada](testes-api.md) | 48 requisições HTTP verificadas com PostgreSQL, Redis e Keycloak 26.4.2 locais |
| Swagger UI | Contrato validado contra o schema OpenAPI 3.0. Chromium carregou os arquivos locais e recebeu 200 no GET autenticado de produtos |
| Oracle | Executável gerado e driver compilados. Os 18 testes com banco real seguem pendentes |

Os **156 testes Rust** somam 135 locais, 19 de PostgreSQL, um de Redis e um de descoberta OIDC. As requisições da aplicação e o teste no navegador são verificações adicionais. A suíte local também foi verificada com o framework sem as features padrão e com o ORM isolado para Oracle. Os projetos gerados para os dois bancos passaram em formatação, Clippy e build. A validação de Redis em ambiente real usou TCP em loopback. O uso de `rediss://` com TLS aguarda homologação.

Para repetir os testes, use o [roteiro da API](testes-api.md), o [teste do Redis](redis.md) e os comandos ao final deste arquivo.

## Histórico da v0.4.0

| Execução | Resultado |
| --- | --- |
| Workspace completo com todas as features | 108 testes locais passaram |
| PostgreSQL 17.12 com TLS 1.3 | 19 testes de integração passaram |
| Descoberta OIDC com limites configurados | 1 teste externo passou |
| Oracle real | 18 testes pendentes |

O total de **128 testes aprovados** inclui os 97 testes do pacote independente. A formatação, o Clippy e a documentação foram verificados. O contrato HTTP da versão anterior continua testando a integração das rotas com o ORM e o banco real.

A primeira tentativa de descobrir os emissores com os limites padrão não completou na conexão ao GitLab.com. A nova opção de tempo de espera permitiu concluir a descoberta com 15 segundos para conectar e 30 segundos por chamada, sem alterar os padrões de 4 e 8 segundos. O teste conferiu os metadados públicos e as chaves de Google, GitLab.com e dos ambientes de homologação e produção do gov.br. Não houve login ou vínculo com contas reais.

## Cobertura da v0.4

| Recurso | Validação |
| --- | --- |
| [JOINs](../../crates/arara-orm/tests/joins.rs) | LEFT JOIN preservou a origem sem destino ativo. A subconsulta IN manteve os parâmetros em ordem |
| [Savepoints](../../crates/arara-orm/tests/savepoints.rs) | Recuperação de conflito de unicidade, veto do hook durante um lote, rollback no nível mais interno, cancelamento e rollback da raiz |
| [Cascata](../../crates/arara-orm/tests/cascade.rs) | Cinco tabelas com chaves estrangeiras e unicidade. Conferidos o ID gerado, a propriedade dos filhos, a preservação de itens omitidos e o rollback por falha |
| [UUID e JSON](../../crates/arara-orm/tests/types.rs) | Relações e consultas com UUID, JSONB, distinção entre SQL NULL e JSON null e ida e volta de valores em lote |
| [Schemas e paginação](../../crates/arara-orm/tests/schema_page.rs) | Dois schemas com chaves iguais e conteúdo diferente. Preload, JOIN, paginação, exclusão lógica, savepoint e recusa de subconsulta entre schemas |
| [Gerador](gerador.md) | Leitura de catálogo real, mapeamento da coluna `type` e compilação da saída como biblioteca independente e via Arara Web |
| [Telemetria](telemetria.md) | Dois eventos para duas leituras, dentro e fora de transação. Validados os contadores e a ausência do SQL e dos parâmetros. Um consumidor externo também exportou o histograma de duração e o contador de linhas |

A suíte existente continua cobrindo o contrato original de CRUD, as migrations versionadas, o AutoMigrate, a exclusão lógica, os hooks, as escritas em lote e os preloads aninhados. O exemplo de catálogo passou duas vezes e a consulta de verificação confirmou que as três tabelas estavam vazias no final.

Um consumidor externo compilou os exemplos dos guias de schema, cascata, JOINs, tipos e savepoints. O exemplo de schema consultou um pedido aberto e verificou que, após a aprovação, a contagem de abertos passou de um a zero.

## Limites

O driver Oracle compilou com a feature isolada e em conjunto com PostgreSQL. Os testes locais verificaram geração de SQL, metadados simulados, conversão dos tipos e comportamento do executor. Sem Oracle Client e instância de teste neste ambiente, a execução de DDL e DML no Oracle ainda requer [homologação](oracle-orm.md). Para o teste de schema Oracle, configure um usuário de testes com nome SQL simples e permissão para criar objetos no próprio schema. A verificação com dois schemas distintos foi executada somente no PostgreSQL.

A telemetria é opcional e os resultados não são um benchmark. O teste de PostgreSQL requer um banco descartável com permissão para criar schemas, permissão de DDL no schema `public` e `public` como schema padrão.

## Repetir a verificação local

Na raiz da distribuição, use Rust estável com Cargo, rustfmt e Clippy. A validação foi feita com Rust 1.98.0 em Linux.

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-features --all-targets -- -D warnings
cargo test --locked --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --all-features --no-deps
```

## Repetir os testes de integração

Configure as [variáveis do banco](bancos.md). Os testes de escrita criam e removem tabelas. Use apenas uma instância descartável com esquema exclusivo, permissão de DDL e, no Oracle, quota no tablespace. Uma falha pode deixar objetos que precisam ser removidos. Escolha o comando correspondente ao banco.

Para a suíte completa, aplique primeiro o [esquema de identidades](identidades-sql.md) de `sql/postgres.sql` ou `sql/oracle.sql`. Os testes de identidade inserem dados fictícios e os preservam.

```sh
ARARA_ORM_TEST=1 ARARA_TEST_ACCOUNTS=1 cargo test --locked --workspace --all-features -- --ignored postgres
ARARA_ORM_TEST=1 ARARA_TEST_ACCOUNTS=1 cargo test --locked --workspace --all-features -- --ignored oracle
```

Para executar apenas o ORM, substitua `--workspace` por `-p arara-orm`. Esse subconjunto dispensa o esquema de identidades. A descoberta OIDC usa internet e é independente dos bancos.

```sh
ARARA_OIDC_CONNECT_MS=15000 ARARA_OIDC_REQUEST_MS=30000 cargo test --locked -p arara --all-features --lib discovery_live -- --ignored --nocapture
```
