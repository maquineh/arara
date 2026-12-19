# Transações aninhadas com savepoints

[English](../savepoints.md) · **Português (Brasil)** · [Todos os guias](README.md)

Use `tx.savepoint(async |sp| { ... })` quando uma parte da operação puder falhar e o restante ainda tiver valor. O bloco compartilha a mesma conexão e transação de `tx`. A chamada `tx.transaction(...)` é equivalente. Somente a confirmação da transação externa torna as alterações definitivas.

## Exemplo de importação

A função abaixo cria uma linha por código positivo. Para um código inválido detectado após inserir um grupo, desfaz o grupo inteiro e continua no próximo. Erros inesperados, como falha de conexão ou de chave estrangeira, encerram a importação. Em um esquema de desenvolvimento, crie a tabela com `db.auto_migrate::<Registro>().await?` antes de chamar a função. Use uma tabela vazia e chaves distintas neste exemplo.

```rust
use arara_orm::{Database, Error, Model, Result};

#[derive(Model)]
#[arara(table = "importacao")]
pub struct Registro {
    id: i64,
}

pub async fn importar(db: &Database) -> Result<Vec<usize>> {
    let grupos = [[1, 2], [3, -4], [5, 6]];
    db.transaction(async |tx| {
        let mut rejeitados = Vec::new();
        for (indice, ids) in grupos.iter().enumerate() {
            let resultado = tx.savepoint(async |sp| {
                for &id in ids {
                    if id <= 0 {
                        return Err(Error::Invalid("código inválido"));
                    }
                    sp.model::<Registro>().create(&Registro { id }).await?;
                }
                Ok(())
            }).await;
            match resultado {
                Ok(()) => {}
                Err(Error::Invalid("código inválido")) => rejeitados.push(indice),
                Err(erro) => return Err(erro),
            }
        }
        Ok(rejeitados)
    }).await
}
```

O retorno é `[1]`, o índice do segundo grupo. A tabela contém os registros 1, 2, 5 e 6. A inserção do código 3 ocorreu antes da rejeição de -4 e foi revertida. Em uma carga real, valide os dados que puder antes de abrir a transação para reduzir a duração dos bloqueios.

## Comportamento

| Evento | Resultado |
| --- | --- |
| A função interna retorna `Ok(valor)` | O pai recebe o valor e pode confirmar ou desfazer todo o trabalho |
| A função interna retorna `Err(erro)` | O ORM reverte até o savepoint. O pai recebe o erro e pode decidir se continua |
| Uma falha de SQL, [hook](ciclo.md) ou [lote](lotes.md) foi capturada e a função interna retorna `Ok` | O nível interno está inválido. O ORM reverte esse nível e devolve `Error::RollbackOnly` |
| A operação e o rollback parcial falham | `Error::Rollback` preserva os dois erros e impede confirmar a transação |
| A tarefa cancela o savepoint após ele começar | A transação que o abriu fica marcada para rollback. A aplicação deve abandonar esse nível |
| O programa usa o handle do pai durante um savepoint ativo | O executor rejeita o comando em vez de misturá-lo às alterações do filho |

Use `sp.model` para todas as consultas dentro da função interna. Uma chamada a `db.model` pega outra conexão do pool. Para criar outro nível, chame `sp.savepoint`. Propague falhas internas com `?` e trate no nível acima somente os casos previstos. Para encerrar o trabalho por completo, retorne o erro até a função de `db.transaction`.

Os nomes `arara_sp_1`, `arara_sp_2` e seguintes são internos. No PostgreSQL, o ORM executa `RELEASE SAVEPOINT` tanto no sucesso quanto após `ROLLBACK TO SAVEPOINT`. No Oracle, o ORM reutiliza o nome correspondente à profundidade e o ponto é descartado no fim da transação. Restrinja os blocos a consultas e DML reversível. Evite DDL, controle manual de transação e procedimentos que façam commit. Reserve as mudanças de estrutura para as [migrations](migrations.md).

## Teste de integração

O [teste dos dois drivers](../../crates/arara-orm/tests/savepoints.rs) usa a tabela `aorm_sp4` e exige um banco descartável, sem a tabela, com as [variáveis de conexão](bancos.md) configuradas. Ele cobre erro de unicidade, falha de hook, aninhamento, uso indevido do handle externo e cancelamento após a gravação.

```sh
cargo test --locked -p arara-orm --lib savepoint_tests
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --features postgres --test savepoints -- --ignored postgres
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --test savepoints -- --ignored oracle
```

Referências oficiais do [PostgreSQL sobre ROLLBACK TO](https://www.postgresql.org/docs/current/sql-rollback-to.html) e [RELEASE](https://www.postgresql.org/docs/current/sql-release-savepoint.html), e do [Oracle 19c sobre SAVEPOINT](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/SAVEPOINT.html) e [ROLLBACK](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/ROLLBACK.html).
