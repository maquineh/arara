# Joins and subqueries

**English** · [Português (Brasil)](pt-BR/joins.md) · [All guides](README.md)

`Query::inner_join` and `Query::left_join` join models by matching equal values in two columns. `filter_in_subquery` restricts a column to the set of values returned by another model's query. All three methods return a read-only `JoinQuery` and work with PostgreSQL and Oracle.

## Products sold and their categories

The example selects products with at least one paid sale. Even if a product has ten paid sales, the IN subquery only checks whether the product belongs to the set. The LEFT JOIN keeps products that have no active category. The projection returns the product name and the category name.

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

If a product has no active category, the second value in the row is `Value::Null(Kind::Text)`. To return only products with an active category, replace `left_join` with `inner_join`. The [integration test](../crates/arara-orm/tests/joins.rs) shows how to use `tx.model` in a transaction.

## Referencing columns

- `t0` refers to the root table. The first joined table gets `t1`, the second gets `t2`, and so on. Unqualified fields refer to `t0`. Use the physical names defined in each model, even when a Rust field has a different name.
- The first argument to a join can reference any table already in the query. The second is an unqualified column name on the new model. For example, `db.model::<Categoria>().inner_join::<Produto>("id", "categoria_id").left_join::<Venda>("t1.id", "produto_id")`.
- `filter`, `filter_op`, `filter_in`, `order_by`, and `order_desc` accept qualified field names. The builder combines all explicit filters with AND in the WHERE clause. An equality filter on the right side of a LEFT JOIN can eliminate unmatched rows. To find products without an active category, use `.filter("t1.id", None::<i64>)`.
- The ORM resolves names from model metadata. It rejects unknown aliases, columns belonging to a different model, incompatible types, SQL fragments, and expressions in field names. Values use separate parameters numbered consecutively across the main query and its subqueries.

## Scope, pagination, and results

| Method | Result |
| --- | --- |
| `select_sql()` and `project_sql(&campos)` | SQL and parameters for inspection before execution |
| `find().await` | One root model per matching row, with `after_find` applied |
| `project(&campos).await` | Rows of `Value` in the requested column order, including columns from different models |
| `count().await` | Number of rows after joins and filtering, before pagination |
| [`paginate(pagina, tamanho)`](schema.md) | A page of root models with the total number of joined rows |
| `limit(n)` and `offset(n)` | A page of joined rows. The builder adds any missing primary keys to the sort order as tiebreakers |

A one-to-many relationship can repeat the root model. To populate child vectors while keeping one row per root record, see [nested preloading](preload.md).

With [soft deletes](ciclo.md), the ORM adds `IS NULL` to the ON clause for joined tables. Soft-deleting the only match on the right of a LEFT JOIN therefore preserves the row on the left. Calling `with_deleted()` or `only_deleted()` on the main query changes only the root's visibility. The IN subquery controls its own scope.

Build the subquery on the same database or transaction instance as the root query. For tenant queries, reuse the same schema executor. Joined tables and subqueries use the source schema. The subquery accepts filters and a soft-delete scope. Apply ordering and pagination to the main query. `JoinQuery` does not support `for_update`, `allow_all`, or `preload`.

## Run the tests

The database tests create and drop `aorm_j_grupo`, `aorm_j_item`, and `aorm_j_venda`. Configure the [drivers](bancos.md) for a dedicated, disposable schema. Run only the database command that matches your environment.

```sh
cargo test --locked -p arara-orm --all-features --test joins
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --features postgres --test joins -- --ignored postgres
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --test joins -- --ignored oracle
```
