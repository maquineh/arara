# Validação do Arara 0.3.0

| Verificação | Resultado |
| --- | --- |
| Workspace completo com todas as features | 80 testes locais passaram |
| PostgreSQL 17.12 com TLS 1.3 | 12 testes de integração passaram |
| Oracle | 11 testes de integração aguardam cliente e servidor |
| Descoberta OIDC pública | A descoberta dos quatro emissores em uma única execução não completou com os tempos de espera padrão |

Os 92 testes aprovados incluem os 63 do pacote independente. A verificação de formatação, o Clippy e a geração da documentação passaram sem avisos.

A [integração HTTP da v0.3](../tests/orm_v3.rs) exerceu os cinco recursos com o roteador Arara e PostgreSQL real. Uma entrada inválida no segundo lote retornou 422 e desfez as gravações do primeiro lote. O DELETE lógico ocultou o filho e o neto do resultado. A restauração trouxe os dois de volta. A [API de estoque](api-orm.md) preservou a verificação de rollback por referência duplicada.

Os testes locais de autenticação e os de identidade no PostgreSQL passaram. A checagem opcional `discovery_live` encontrou falhas intermitentes em chamadas de rede. Uma consulta separada obteve os documentos e as chaves públicas de Google, GitLab.com e gov.br em homologação e produção. Em uma cópia de diagnóstico separada, elevar os limites de conexão e requisição de 4 e 8 segundos para 15 e 30 segundos permitiu completar a checagem dos quatro emissores em 20,64 segundos. Esse teste adicional não entra no total. O pacote preserva o código de autenticação e os limites da v0.2. Nenhuma conta real foi autenticada.

## O que foi verificado

| Área | Evidência |
| --- | --- |
| [AutoMigrate](../crates/arara-orm/tests/automigrate.rs) | A prévia não criou a tabela. Duas chamadas concorrentes somaram um único ALTER com duas colunas opcionais. Repetir a operação devolveu plano vazio. Uma coluna incompatível bloqueou a alteração |
| [Exclusão lógica e hooks](../crates/arara-orm/tests/lifecycle.rs) | A consulta comum ocultou a linha marcada. A restauração preservou o ID. Falhas em callbacks posteriores ao INSERT, UPDATE e DELETE desfizeram a escrita |
| [Operações em lote](../crates/arara-orm/tests/batch.rs) | Uma falha em grupo posterior desfez os grupos anteriores. As chaves geradas foram associadas aos modelos correspondentes. A tentativa de confirmar uma transação invalidada foi recusada |
| [Preload aninhado](../crates/arara-orm/tests/nested.rs) | Um executor simulado contou consultas para até 1.801 chaves de origem e testou relações com quatro níveis, ramos, destino compartilhado e tabela de ligação com exclusão lógica |
| [Catálogo executável](catalogo.md) | A primeira prévia listou três comandos. Após `up`, a prévia ficou vazia. Duas execuções de `demo` verificaram a visibilidade dos descendentes após excluir e restaurar. As três tabelas terminaram vazias |
| [Contrato original](../crates/arara-orm/tests/contract.rs) | IDs gerados, valores opcionais, decimais, quatro formas de relacionamento, bloqueio de linha, commit, rollback e descarte de transação |

### Atualização da v0.2

Em um PostgreSQL descartável, a CLI da v0.2 criou a tabela `livros` e seu índice. Inserimos um livro antes da atualização. Um programa Rust externo com a v0.3 reconheceu o modelo antigo sem DDL e calculou somente `ALTER TABLE livros ADD COLUMN removido_em TIMESTAMP(6)` para o novo modelo. A aplicação preservou o registro e sua chave. O teste excluiu logicamente e restaurou o livro, verificou o plano vazio e confirmou que a CLI v0.3 reconheceu os dois checksums anteriores. A execução de `up` não reaplicou versões.

Em outro esquema temporário, a CLI aplicou as duas migrations, repetiu `up` sem alterações, executou o CRUD de livros e reverteu as versões com duas chamadas `down 1`.

### Limites de validação

O compilador, o Clippy, os testes de SQL e os testes de mapeamento verificaram o código Oracle sem conexão com servidor. Não havia Oracle Client nem instância configurada para homologação. Verifique [a leitura com DUAL](oracle-orm.md) e rode os testes de integração em esquema descartável antes de usar em produção. Nenhum teste mediu desempenho sob carga.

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
cargo test --locked -p arara --all-features --lib discovery_live -- --ignored --nocapture
```
