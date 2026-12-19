# Homologação no Oracle Database 19c

[English](../oracle19c.md) · **Português (Brasil)** · [Todos os guias](README.md)

**Pendente de execução em banco real.** A compilação do driver OCI, a geração das instruções Oracle e os testes locais de tipos não validam a integração com o servidor. O [roteiro de homologação](../../release/oracle19c.sh) executa 21 testes de integração e falha se algum deles deixar de confirmar sucesso.

## Ambiente

Use um executor Linux isolado com Rust 1.98, dependências nativas de compilação, Oracle Instant Client no caminho do carregador e Oracle Net com a cadeia de confiança do servidor. Configure `TNS_ADMIN` para a pasta com as configurações do cliente e o wallet quando necessário. Veja [conexões e pools](bancos.md).

Crie, na PDB de testes, um usuário novo exclusivo da execução com nome maiúsculo como `ARARA_TEST_1234`, schema vazio, permissão de conexão, criação de tabelas, índices próprios, sequência quando necessária e quota limitada em tablespace de testes. O roteiro cria e remove objetos e pode deixar tabelas após uma falha. Não reutilize uma conta de aplicação nem use a conta administrativa. O descarte do usuário e do schema é responsabilidade do provisionador do ambiente.

| Variável | Origem |
| --- | --- |
| `ARARA_ORACLE_DSN` | Secret com `tcps://host:2484/servico`, sem senha na URL |
| `ARARA_ORACLE_USER` | Secret do usuário temporário |
| `ARARA_ORACLE_PASSWORD` | Secret da senha temporária |
| `ARARA_ORACLE_TEST_SCHEMA` | Nome do schema confirmado separadamente, igual ao usuário |

Execute `bash release/oracle19c.sh` na raiz do projeto. O primeiro acesso da [sonda](../../examples/oracle19c.rs) consulta `PRODUCT_COMPONENT_VERSION.VERSION_FULL` e `SYS_CONTEXT`. Ela exige major 19, TCPS confirmado pela sessão, schema atual igual ao usuário e nenhum objeto em `USER_OBJECTS`. Só então cria a tabela de identidades de [sql/oracle.sql](../../sql/oracle.sql). Uma conexão sem OCI, identificação divergente ou falha na consulta encerra a validação antes do DDL.

## Critério de aceite

Arquive a versão do servidor, o commit e o resultado dos 21 testes. A suíte inclui o pool, tipos, login OIDC e vínculos, API HTTP, CRUD, transações, savepoints, migrations, AutoMigrate, lote, relacionamentos, exclusão lógica, telemetria, CQRS, Saga concorrente e auditoria com rollback. O teste é serial para limitar concorrência entre casos que usam o mesmo schema. Os casos de disputa mantêm seus próprios pools paralelos.

Para executar pelo GitHub Actions, prepare um runner descartável com os rótulos `self-hosted`, `linux` e `oracle19c` no ambiente `oracle19c`. Configure os três secrets e a variável de confirmação da tabela. Escolha a operação `oracle19c` na tag `v1.0.0`. O fluxo só executa mediante acionamento manual.
