# Relacionamentos aninhados

[English](../preload.md) · **Português (Brasil)** · [Todos os guias](README.md)

A consulta pode carregar uma página de categorias, os produtos de todas elas e a marca de cada produto em três consultas quando cada etapa tem até 900 chaves distintas. Se vários produtos usam a mesma marca, o ORM busca essa marca uma vez. Cada produto recebe uma cópia em memória.

## Exemplo em Rust

O módulo abaixo pode ser usado como `src/lib.rs` de um projeto que dependa de `arara-orm`. Ele pressupõe três tabelas com as colunas persistidas dos modelos. Declare as chaves estrangeiras e os índices nas [migrations](migrations.md). Os campos `#[arara(skip)]` recebem os dados das relações e ficam fora do SQL.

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

Uma categoria sem produtos recebe um vetor vazio. Se a marca foi excluída logicamente ou `marca_id` é nulo, `produto.marca` fica como `None`. Para o Arara Web, importe de `arara::orm` e acrescente `crate_path = "arara::orm"` aos atributos de modelo.

## Composição e execução

Cada plano descreve o que carregar para um tipo de origem. O sufixo `_with` permite passar um plano do tipo de destino como último argumento. Para combinar ramos, encadeie métodos no mesmo plano. Para aprofundar um ramo, passe mais um subplano. A profundidade fica explícita no código. Consulte o [teste de quatro níveis](../../crates/arara-orm/tests/nested.rs) para ver um exemplo com dois ramos.

| Método de uma etapa | Método com subplano | Onde fica a chave | Valor entregue à função de atribuição |
| --- | --- | --- | --- |
| `has_many::<Filho>` | `has_many_with::<Filho>` | No filho | `Vec<Filho>` |
| `has_one::<Filho>` | `has_one_with::<Filho>` | No filho, com unicidade | `Option<Filho>` |
| `belongs_to::<Pai>` | `belongs_to_with::<Pai>` | Na origem | `Option<Pai>` |
| `many_to_many::<Vinculo, T>` | `many_to_many_with::<Vinculo, T>` | No vínculo, origem antes de destino | `Vec<T>` |

- A função de atribuição recebe uma referência mutável à origem. Use uma função ou uma closure sem capturas e preencha apenas o campo de relação. O destino precisa implementar `Clone`.
- `find`, `first` e `get` carregam modelos e aceitam `preload`. Os atalhos `preload_has_many`, `preload_has_one`, `preload_belongs_to` e `preload_many_to_many` da versão anterior continuam disponíveis. A [referência de relações](relacionamentos.md) descreve o uso separado das funções.
- Para reutilizar um plano, passe `plano.clone()` a cada consulta. Só as funções são compartilhadas. As consultas leem os dados novamente. O método `apply` preenche um conjunto já carregado e pode deixar ramos anteriores preenchidos caso um ramo posterior falhe.
- O ORM descarta chaves duplicadas em cada relação e divide a consulta em lotes de até 900 valores. O próximo nível reúne os destinos de todos os lotes antes de consultar. Uma relação N:N busca os vínculos e depois os destinos. Um ramo sem dados não dispara consultas adicionais. Ramos diferentes executam consultas independentes, mesmo quando apontam para uma mesma tabela.
- Cada destino e cada tabela de ligação usam o escopo padrão de exclusão lógica, mesmo quando a origem usa `with_deleted()`. O hook `after_find` roda quando o modelo é decodificado, antes de carregar as relações desse modelo. A projeção das chaves na tabela de ligação dispensa a criação de modelos.
- Para consultar na mesma transação, use `tx.model::<Categoria>().preload(catalogo()).find().await?` ou `catalogo().apply(tx, categorias).await?` com `tx` do tipo `&Transaction`. O isolamento depende do banco e da transação. A paginação limita os registros de origem. Todos os descendentes relacionados ficam em memória.
