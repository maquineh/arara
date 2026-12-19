# Escritas em lote

[English](../lotes.md) · **Português (Brasil)** · [Todos os guias](README.md)

Os quatro métodos aceitam uma fatia de entrada e um tamanho máximo de grupo maior que zero. Cada chamada com dados usa **uma única transação**, mesmo quando há vários comandos SQL. Se a aplicação já usa `tx.model`, a chamada participa da transação em andamento. Uma falha durante o processamento reverte a operação ou marca a transação externa para rollback. Propague o erro com `?`.

| Método | Comportamento | Retorno |
| --- | --- | --- |
| `create_in_batches(&itens, tamanho)` | Insere na ordem recebida. Conserva a correspondência entre cada item e sua chave | `Vec<M>` com os valores enviados e as chaves atribuídas |
| `save_in_batches(&itens, tamanho)` | Executa `save` por registro, na ordem recebida. Uma chave ausente afeta zero linhas | Total de linhas afetadas |
| `update_in_batches(&ids, &alteracoes, tamanho)` | Aplica os mesmos valores a cada conjunto de chaves primárias | Total de linhas afetadas |
| `delete_in_batches(&ids, tamanho)` | Usa a exclusão lógica quando o modelo declara `#[arara(soft_delete)]`. Nos outros modelos, exclui fisicamente | Total de linhas afetadas |

## Importar e corrigir um catálogo

O exemplo supõe uma tabela nova `aorm_catalogo`. Para testar em um esquema descartável, prepare a tabela com `db.auto_migrate::<Produto>().await?` antes de chamar `importar`. O código usa chaves explícitas para combinar várias linhas em um mesmo INSERT.

```rust
use arara_orm::{Database, Model, NaiveDateTime, Result, Value};

#[derive(Model)]
#[arara(table = "aorm_catalogo")]
struct Produto {
    id: i64,
    nome: String,
    ativo: bool,
    #[arara(soft_delete)]
    excluido_em: Option<NaiveDateTime>,
}

async fn importar(db: &Database) -> Result<()> {
    let produtos = ["Caderno", "Caneta", "Lápis"].into_iter()
        .enumerate()
        .map(|(i, nome)| Produto {
            id: i as i64 + 1,
            nome: nome.to_owned(),
            ativo: true,
            excluido_em: None,
        })
        .collect::<Vec<_>>();

    db.transaction(async |tx| {
        let mut novos = tx.model::<Produto>()
            .create_in_batches(&produtos, 100).await?;
        novos[0].nome = "Caderno A5".into();
        tx.model::<Produto>().save_in_batches(&novos[..1], 100).await?;

        let alteracoes = [("ativo", Value::from(false))];
        tx.model::<Produto>()
            .update_in_batches(&[2, 3], &alteracoes, 100).await?;
        tx.model::<Produto>().delete_in_batches(&[3], 100).await?;
        Ok(())
    }).await
}
```

Ao concluir, o produto 1 tem o nome corrigido. O produto 2 está inativo. O produto 3 continua na tabela com a data de exclusão preenchida e fica oculto nas consultas comuns. Se qualquer etapa falhar, as quatro operações são desfeitas.

## Escolher o tamanho

- **Inserção com chave explícita e sem hooks.** O PostgreSQL usa `INSERT ... VALUES (...), (...)`. O Oracle usa `INSERT ALL ... SELECT 1 FROM DUAL` contra uma tabela local. O ORM reduz o grupo se o total de parâmetros do INSERT múltiplo ultrapassar 60.000 no PostgreSQL ou 900 no Oracle. Um grupo com apenas um item usa o INSERT comum.
- **Chave gerada pelo banco ou hooks ativos.** Cada item usa `create`, preservando a ordem dos callbacks e o ID devolvido pelo banco. Para consultar colunas modificadas por triggers, releia os registros.
- **Alterações iguais para vários IDs.** Prefira `update_in_batches`. Tanto esse método quanto `delete_in_batches` removem IDs repetidos após validar e converter o tipo da chave. Cada grupo contém até 1.000 IDs e dispara os hooks da operação uma vez por instrução SQL. `save_in_batches` permite valores diferentes por item e chama os hooks de `save` para cada um. A repetição de um ID em `save_in_batches` produz escritas sucessivas.
- **Memória e duração da transação.** O tamanho controla os grupos de comandos. A fatia original, os IDs distintos e o vetor de retorno ainda podem consumir memória proporcional à entrada. Para importações muito grandes, divida os dados em chamadas menores se o negócio permitir confirmações parciais.

Inicie a operação diretamente com `db.model::<M>()` ou `tx.model::<M>()`. Os métodos recusam filtros e escopos adicionais, `allow_all`, paginação, bloqueio, ordenação e preload. Uma entrada vazia com tamanho válido devolve zero ou um vetor vazio, sem enviar SQL. Os identificadores devem ser únicos no contexto da aplicação. Se uma gravação também precisa de filtro por locatário, use consultas com ambos os critérios dentro de uma transação.

## Testes

O [contrato dos lotes](../../crates/arara-orm/tests/batch.rs) verifica a divisão dos grupos, os parâmetros e a recuperação de falhas. O primeiro comando dispensa servidor. Escolha apenas uma das duas linhas seguintes, conforme as [variáveis do banco](bancos.md), em esquema de teste descartável e exclusivo. A suíte cria e remove tabelas.

```sh
cargo test --locked -p arara-orm --all-features --test batch
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --features postgres --test batch -- --ignored postgres_batch
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --test batch -- --ignored oracle_batch
```

Consulte as [restrições de INSERT em várias tabelas do Oracle 19c](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/INSERT.html) e os [limites de parâmetros do PostgreSQL](https://www.postgresql.org/docs/current/limits.html).
