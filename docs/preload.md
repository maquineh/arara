# Nested relationships

**English** · [Português (Brasil)](pt-BR/preload.md) · [All guides](README.md)

The ORM can load a page of categories, all their products, and each product's brand in three queries when each step has at most 900 distinct keys. If several products share a brand, the ORM fetches it once and gives each product an in-memory copy.

## Rust example

You can use the following module as `src/lib.rs` in a project that depends on `arara-orm`. It assumes three tables with columns for the models' persisted fields. Declare foreign keys and indexes in your [migrations](migrations.md). Fields marked `#[arara(skip)]` hold related data and stay out of the generated SQL.

```rust
use arara_orm::{Database, Model, NaiveDateTime, Preload, Result};

#[derive(Model, Debug)]
#[arara(table = "categorias")]
pub struct Categoria {
    pub id: i64,
    #[arara(skip)]
    pub produtos: Vec<Produto>,
}

#[derive(Model, Clone, Debug)]
#[arara(table = "produtos")]
pub struct Produto {
    pub id: i64,
    pub categoria_id: i64,
    pub marca_id: Option<i64>,
    #[arara(skip)]
    pub marca: Option<Marca>,
}

#[derive(Model, Clone, Debug)]
#[arara(table = "marcas")]
pub struct Marca {
    pub id: i64,
    pub nome: String,
    #[arara(soft_delete)]
    pub excluida_em: Option<NaiveDateTime>,
}

pub fn catalogo() -> Preload<Categoria> {
    let produtos = Preload::<Produto>::new()
        .belongs_to::<Marca>(Produto::COL_MARCA_ID, |p, marca| p.marca = marca);

    Preload::<Categoria>::new().has_many_with::<Produto>(
        Produto::COL_CATEGORIA_ID,
        |c, produtos| c.produtos = produtos,
        produtos,
    )
}

pub async fn pagina(db: &Database) -> Result<Vec<Categoria>> {
    db.model::<Categoria>()
        .order_by(Categoria::COL_ID)
        .limit(20)
        .preload(catalogo())
        .find().await
}

pub async fn preencher(db: &Database, categorias: &mut [Categoria]) -> Result<()> {
    catalogo().apply(db, categorias).await
}
```

A category with no products gets an empty vector. If the brand has been soft-deleted or `marca_id` is null, `produto.marca` remains `None`. In Arara Web, import the types from `arara::orm` and add `crate_path = "arara::orm"` to the model attributes.

## Building and running a preload plan

Each plan describes what to load for a source type. Methods ending in `_with` take a plan for the target type as their final argument. Chain methods on the same plan to combine branches. To go deeper on one branch, pass another nested plan. This makes the depth explicit in code. The [four-level test](../crates/arara-orm/tests/nested.rs) shows an example with two branches.

| Single-step method | Method with nested plan | Key location | Value passed to the assignment function |
| --- | --- | --- | --- |
| `has_many::<Filho>` | `has_many_with::<Filho>` | On the child | `Vec<Filho>` |
| `has_one::<Filho>` | `has_one_with::<Filho>` | On the child, with a uniqueness constraint | `Option<Filho>` |
| `belongs_to::<Pai>` | `belongs_to_with::<Pai>` | On the source | `Option<Pai>` |
| `many_to_many::<Vinculo, T>` | `many_to_many_with::<Vinculo, T>` | On the join table, source key first and target key second | `Vec<T>` |

- The assignment function receives a mutable reference to the source. Use a function or a noncapturing closure and populate only the relationship field. The target must implement `Clone`.
- `find`, `first`, and `get` load models and support `preload`. The previous release's `preload_has_many`, `preload_has_one`, `preload_belongs_to`, and `preload_many_to_many` shortcuts are still available. The [relationship reference](relacionamentos.md) explains how to use the functions independently.
- To reuse a plan, pass `plano.clone()` to each query. Only the functions are shared. Each query reads fresh data. The `apply` method populates a collection you have already loaded. If a later branch fails, earlier branches may remain populated.
- For each relationship, the ORM deduplicates keys and splits queries into batches of up to 900 values. Before querying the next level, it gathers targets from all batches. A many-to-many relationship fetches links first and targets second. Empty branches trigger no additional queries. Separate branches run independent queries even if they reference the same table.
- Each target and join table uses the default soft-delete scope, even when the source uses `with_deleted()`. The `after_find` hook runs when the ORM decodes a model, before loading that model's relationships. Projecting keys from the join table avoids constructing models for those rows.
- To query within the same transaction, use `tx.model::<Categoria>().preload(catalogo()).find().await?` or `catalogo().apply(tx, categorias).await?` with `tx` of type `&Transaction`. Isolation depends on the database and transaction. Pagination limits the source records. All related descendants stay in memory.
