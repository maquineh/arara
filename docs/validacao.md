# Validação do Arara 0.4.0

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
| [JOINs](../crates/arara-orm/tests/joins.rs) | LEFT JOIN preservou a origem sem destino ativo. A subconsulta IN manteve os parâmetros em ordem |
| [Savepoints](../crates/arara-orm/tests/savepoints.rs) | Recuperação de conflito de unicidade, veto do hook durante um lote, rollback no nível mais interno, cancelamento e rollback da raiz |
| [Cascata](../crates/arara-orm/tests/cascade.rs) | Cinco tabelas com chaves estrangeiras e unicidade. Conferidos o ID gerado, a propriedade dos filhos, a preservação de itens omitidos e o rollback por falha |
| [UUID e JSON](../crates/arara-orm/tests/types.rs) | Relações e consultas com UUID, JSONB, distinção entre SQL NULL e JSON null e ida e volta de valores em lote |
| [Schemas e paginação](../crates/arara-orm/tests/schema_page.rs) | Dois schemas com chaves iguais e conteúdo diferente. Preload, JOIN, paginação, exclusão lógica, savepoint e recusa de subconsulta entre schemas |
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
