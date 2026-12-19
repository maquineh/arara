# JOINs e subconsultas

[English](../joins.md) · **Português (Brasil)** · [Todos os guias](README.md)

`Query::inner_join` e `Query::left_join` vinculam modelos por igualdade entre duas colunas. `filter_in_subquery` restringe uma coluna ao conjunto produzido por outro modelo. As três operações retornam um `JoinQuery` de leitura. As consultas funcionam em PostgreSQL e Oracle.

## Produtos vendidos e suas categorias

O exemplo seleciona os produtos cujo conjunto de vendas inclui pelo menos uma venda paga. Mesmo que um produto tenha dez vendas pagas, a subconsulta IN só testa a participação do produto no conjunto. O LEFT JOIN preserva os produtos sem categoria ativa. O resultado projeta o nome do produto e o nome da categoria.

```rust
use arara_orm::{Database, Model, NaiveDateTime, Result, Value};

#[derive(Model)]
#[arara(table = "produtos")]
struct Produto {
    id: i64,
    nome: String,
    categoria_id: Option<i64>,
}

#[derive(Model)]
#[arara(table = "categorias")]
struct Categoria {
    id: i64,
    nome: String,
    #[arara(soft_delete)]
    excluida_em: Option<NaiveDateTime>,
}

#[derive(Model)]
#[arara(table = "vendas")]
struct Venda {
    id: i64,
    produto_id: i64,
    paga: bool,
}

pub async fn relatorio(db: &Database) -> Result<Vec<Vec<Value>>> {
    let pagas = db.model::<Venda>().filter("paga", true);
    let consulta = db.model::<Produto>()
        .left_join::<Categoria>("categoria_id", "id")
        .filter_in_subquery("id", "produto_id", pagas)
        .order_by("t0.nome")
        .limit(25);
    let campos = ["t0.nome", "t1.nome"];
    let plano = consulta.project_sql(&campos)?;
    println!("{}", plano.sql);
    consulta.project(&campos).await
}
```

Se o produto não possuir uma categoria ativa, a segunda posição da linha será `Value::Null(Kind::Text)`. Para retornar somente produtos com categoria ativa, troque `left_join` por `inner_join`. O [teste de integração](../../crates/arara-orm/tests/joins.rs) mostra a variante com `tx.model` em uma transação.

## Como referenciar as colunas

- `t0` corresponde à tabela raiz. A primeira junção recebe `t1`, a segunda `t2`, e assim por diante. Campos sem prefixo referenciam `t0`. Use os nomes físicos definidos no modelo, inclusive quando um campo Rust tiver outro nome.
- O primeiro argumento de uma junção pode apontar para qualquer tabela já introduzida. O segundo é o nome simples de uma coluna do novo modelo. Por exemplo, `db.model::<Categoria>().inner_join::<Produto>("id", "categoria_id").left_join::<Venda>("t1.id", "produto_id")`.
- `filter`, `filter_op`, `filter_in`, `order_by` e `order_desc` aceitam campos qualificados. Todos os filtros explícitos entram no WHERE com AND. Um filtro de igualdade sobre uma coluna à direita do LEFT JOIN pode eliminar linhas sem correspondência. Para encontrar produtos sem categoria ativa use `.filter("t1.id", None::<i64>)`.
- A resolução de nomes usa os metadados dos modelos. Aliases inexistentes, colunas de outro modelo, tipos incompatíveis, fragmentos SQL e campos com expressões são rejeitados. Os valores usam parâmetros separados, com numeração contínua entre consulta principal e subconsultas.

## Escopo, paginação e resultado

| Método | Resultado |
| --- | --- |
| `select_sql()` e `project_sql(&campos)` | SQL e parâmetros para inspecionar antes da execução |
| `find().await` | Modelos da raiz com `after_find`, um por linha encontrada |
| `project(&campos).await` | Linhas de `Value` na ordem indicada, inclusive colunas de diferentes modelos |
| `count().await` | Número de linhas após a junção e os filtros, antes de aplicar paginação |
| [`paginate(pagina, tamanho)`](schema.md) | Uma página de modelos da raiz com o total de linhas da junção |
| `limit(n)` e `offset(n)` | Página da junção. A ordenação ganha as chaves primárias que faltarem como critérios de desempate |

Uma relação 1:N pode repetir o modelo raiz. Para preencher vetores de filhos e preservar uma linha por registro da raiz, consulte [preloads aninhados](preload.md).

Com [exclusão lógica](ciclo.md), as tabelas vinculadas recebem `IS NULL` no ON. Assim, a exclusão lógica do único registro à direita do LEFT JOIN preserva a linha da esquerda. `with_deleted()` e `only_deleted()` na consulta principal mudam apenas a visibilidade da raiz. A consulta IN controla o próprio escopo.

Crie a subconsulta na mesma instância de banco ou transação da raiz. Reutilize o mesmo executor de esquema em consultas com locatários. Tabelas vinculadas e subconsultas usam o mesmo esquema da origem. A subconsulta aceita filtros e escopo de exclusão lógica. Ordenação e paginação pertencem à consulta principal. `for_update`, `allow_all` e `preload` não podem ser combinados com `JoinQuery`.

## Executar testes

Os testes externos criam e removem as tabelas `aorm_j_grupo`, `aorm_j_item` e `aorm_j_venda`. Configure os [drivers](bancos.md) em um esquema descartável exclusivo. Escolha apenas o comando externo do banco disponível.

```sh
cargo test --locked -p arara-orm --all-features --test joins
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --features postgres --test joins -- --ignored postgres
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --test joins -- --ignored oracle
```
