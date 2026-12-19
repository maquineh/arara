# AutoMigrate

[English](../automigrate.md) · **Português (Brasil)** · [Todos os guias](README.md)

Use `plan_migration::<M>()` para comparar um modelo com o catálogo do banco e ver o SQL previsto. A chamada só consulta metadados. Execute `auto_migrate::<M>()` para recalcular o plano, aplicar o DDL e conferir o resultado. Os dois métodos retornam `arara_orm::automigrate::Plan` com o nome da tabela, a lista de comandos e o método `is_empty()`.

## Exemplo

O exemplo abaixo presume uma conexão `Database` configurada para [PostgreSQL ou Oracle](bancos.md). Execute a atualização durante a implantação, com uma credencial autorizada a executar DDL. No Arara integrado importe os tipos de `arara::orm` e inclua `crate_path = "arara::orm"` no atributo da struct.

```rust
use arara_orm::{Database, Model, NaiveDateTime, Result};

#[derive(Model)]
#[arara(table = "tarefas")]
struct Tarefa {
    #[arara(generated)]
    id: i64,
    descricao: String,
    prazo: Option<NaiveDateTime>,
    #[arara(soft_delete)]
    excluida_em: Option<NaiveDateTime>,
}

async fn preparar(db: &Database, aplicar: bool) -> Result<()> {
    let plano = db.plan_migration::<Tarefa>().await?;
    for comando in &plano.statements {
        println!("{comando}");
    }
    if aplicar && !plano.is_empty() {
        let resultado = db.auto_migrate::<Tarefa>().await?;
        println!("{} comando(s) aplicado(s)", resultado.statements.len());
    }
    Ok(())
}
```

Se a tabela já contém `id` e `descricao` compatíveis, o plano acrescenta as duas colunas opcionais. As linhas existentes recebem NULL em ambas e continuam visíveis. Uma nova chamada com o mesmo modelo devolve uma lista vazia.

```sql
-- PostgreSQL
ALTER TABLE tarefas ADD COLUMN prazo TIMESTAMP(6), ADD COLUMN excluida_em TIMESTAMP(6)
```

```sql
-- Oracle
ALTER TABLE tarefas ADD (prazo TIMESTAMP(6), excluida_em TIMESTAMP(6))
```

## Decisões de atualização

| Situação encontrada | Ação |
| --- | --- |
| Tabela ausente | Criar com chave primária simples. Atributo `generated` gera uma coluna IDENTITY |
| Nova coluna `Option<T>` | Acrescentar em um único ALTER TABLE, agrupando as adições |
| Coluna existente fora do modelo ou campo marcado com `skip` | Preservar a coluna existente e ignorar o campo em memória |
| Nova coluna obrigatória, mesmo em tabela vazia | Interromper antes do DDL. Prever valor inicial e migração de dados |
| Incompatibilidade de tipo, nulabilidade, chave primária, identidade ou coluna calculada mapeada para escrita | Interromper com `Error::Migration` |
| Índices secundários, unicidade, vínculos, mudança de nome ou remoção | Definir por [migrations versionadas](migrations.md) |

A comparação utiliza nomes físicos simples, com esquema opcional. Um campo opcional renomeado pode ser entendido como coluna nova. Para preservar o nome existente, use `#[arara(column = "nome_anterior")]`. Colunas obrigatórias extras sem valor padrão podem impedir novos INSERTs. Verifique esses casos ao mapear tabelas legadas. A conferência de metadados não valida os dados armazenados, os defaults, as regras de negócio nem todas as restrições da tabela.

## Tipos criados

| Campo Rust | PostgreSQL | Oracle |
| --- | --- | --- |
| `i64` | BIGINT | NUMBER(19) |
| `i32` | INTEGER | NUMBER(10) |
| `bool` | BOOLEAN | NUMBER(1) com CHECK para 0 e 1 |
| `String` | TEXT | VARCHAR2(1000 CHAR) |
| `Vec<u8>` | BYTEA | RAW(2000) |
| `Decimal` | NUMERIC | NUMBER |
| `f64` | DOUBLE PRECISION | BINARY_DOUBLE |
| `NaiveDateTime` | TIMESTAMP(6) | TIMESTAMP(6) |
| [`Uuid`](tipos.md) | UUID | RAW(16) |
| [`Json`](tipos.md) | JSONB | VARCHAR2(4000 BYTE) com validação de documento |

O contrato de tipos aceita VARCHAR preexistente no PostgreSQL e reconhece VARCHAR2 e RAW de outros tamanhos no Oracle. Limites de tamanho e escala decimal existentes continuam valendo. No Oracle, NUMBER com escala zero e precisão 1, 10 ou 19 é interpretado como booleano ou inteiro. Quando for necessário controlar precisão, escala, comprimento ou defaults por coluna, use scripts revisados.

## Operação e concorrência

- Cada chamada atende um modelo em uma conexão própria. A prévia não reserva o esquema. Se precisar executar exatamente o SQL aprovado em revisão, salve-o como migration versionada.
- No PostgreSQL, a execução usa a trava transacional do migrador de scripts. O DDL e a conferência posterior participam da mesma transação. Use o isolamento padrão READ COMMITTED e um `search_path` confiável. Tabelas temporárias, herdadas e encontradas em outro esquema sem qualificação ficam fora do fluxo automático.
- No Oracle, cada chamada reúne as alterações em um único DDL. O commit implícito pode preservar uma alteração mesmo quando a verificação subsequente falha. Execute um único processo de implantação por vez. Após falha, confira o catálogo e repita a prévia antes de aplicar.
- AutoMigrate consulta a estrutura atual e não mantém histórico de versões nem comandos de reversão. Evite administrar os mesmos objetos simultaneamente pelos dois mecanismos.

## Conferir em um banco descartável

O [teste de contrato](../../crates/arara-orm/tests/automigrate.rs) usa uma tabela exclusiva chamada `aorm_auto3`, grava dados, evolui o esquema, testa incompatibilidade e remove a tabela ao final. Execute só em um esquema de teste configurado, sem essa tabela.

```sh
cargo test --locked -p arara-orm --all-features --lib automigrate
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --features postgres --test automigrate -- --ignored postgres
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --test automigrate -- --ignored oracle
```

## Referências de catálogo

- [PostgreSQL, pg_attribute](https://www.postgresql.org/docs/17/catalog-pg-attribute.html) e [pg_constraint](https://www.postgresql.org/docs/17/catalog-pg-constraint.html).
- [Oracle 19c, ALL_TAB_COLS](https://docs.oracle.com/en/database/oracle/oracle-database/19/refrn/ALL_TAB_COLS.html), [ALL_CONSTRAINTS](https://docs.oracle.com/en/database/oracle/oracle-database/19/refrn/ALL_CONSTRAINTS.html) e [ALTER TABLE](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/ALTER-TABLE.html).
