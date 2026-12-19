# Relacionamentos no Arara ORM

[English](../relacionamentos.md) · **Português (Brasil)** · [Todos os guias](README.md)

As funções de `arara_orm::relation` recebem modelos já carregados e buscam as entidades relacionadas em lote. Também funcionam via `arara::orm::relation`. A posição de cada item da saída acompanha a posição da origem, mesmo quando a lista repete um registro. Isso permite usar `zip` para montar a resposta, sem uma ida ao banco a cada acesso a um campo.

| Função | Onde está a chave estrangeira | Resultado por registro de origem |
| --- | --- | --- |
| `has_many::<Pai, Filho>` | Em Filho | `Vec<Filho>` ordenado pela chave primária |
| `has_one::<Pai, Filho>` | Em Filho, com UNIQUE | `Option<Filho>`. Mais de um filho produz erro |
| `belongs_to::<Filho, Pai>` | Em Filho | `Option<Pai>`. Chave nula ou pai ausente produz None |
| `many_to_many::<Origem, Vinculo, Destino>` | Duas colunas de Vinculo | `Vec<Destino>` sem repetições, ordenado pela chave em memória |

Para buscar vários níveis ou ramos na mesma cadeia de consulta, use [preloads aninhados](preload.md). Com [exclusão lógica](ciclo.md), cada consulta aos filhos ou à tabela de ligação ignora registros marcados por padrão.

## Uma categoria com vários produtos

Use o nome de coluna do SQL ou as constantes `COL_*` geradas pela macro. No exemplo, a coluna física `categoria_id` corresponde ao campo Rust `categoria`. O campo `produtos` só existe em memória. O carregamento é explícito e preencher esse campo não grava produtos no banco.

```rust
use arara_orm::{Executor, Model, Result, relation};

#[derive(Model, Clone)]
#[arara(table = "categorias")]
struct Categoria {
    id: i64,
    nome: String,
    #[arara(skip)]
    produtos: Vec<Produto>,
}

#[derive(Model, Clone)]
#[arara(table = "produtos")]
struct Produto {
    id: i64,
    #[arara(column = "categoria_id")]
    categoria: Option<i64>,
    nome: String,
}

async fn preencher(db: &dyn Executor, categorias: &mut [Categoria]) -> Result<()> {
    let grupos = relation::has_many::<Categoria, Produto>(
        db, categorias, Produto::COL_CATEGORIA,
    ).await?;
    for (categoria, produtos) in categorias.iter_mut().zip(grupos) {
        categoria.produtos = produtos;
    }
    Ok(())
}

async fn categorias_dos_produtos(
    db: &dyn Executor, produtos: &[Produto],
) -> Result<Vec<Option<Categoria>>> {
    relation::belongs_to::<Produto, Categoria>(
        db, produtos, Produto::COL_CATEGORIA,
    ).await
}
```

Para uma relação 1:1, use `has_one` com a mesma ordem de tipos de `has_many`. Defina uma restrição UNIQUE na chave estrangeira. Se houver duplicação, a consulta sinaliza `Error::Relation` em vez de escolher um registro.

## Carregamento na própria consulta

Também é possível preencher a relação na cadeia de métodos do modelo. A consulta abaixo seleciona até 20 categorias. Quando há resultados, uma segunda consulta busca os produtos de todas elas. O mesmo código funciona em uma transação substituindo `db.model` por `tx.model`.

```rust
async fn listar(db: &arara_orm::Database) -> Result<Vec<Categoria>> {
    db.model::<Categoria>()
        .order_by(Categoria::COL_NOME)
        .limit(20)
        .preload_has_many::<Produto>(Produto::COL_CATEGORIA, |pai, filhos| {
            pai.produtos = filhos;
        })
        .find().await
}
```

`preload_has_one::<Filho>` e `preload_belongs_to::<Pai>` entregam uma opção à função que preenche o campo. `preload_many_to_many::<Vinculo, Destino>` recebe as colunas de origem e destino do vínculo e entrega um vetor. Marque o campo de destino com `#[arara(skip)]`. O [teste de contrato](../../crates/arara-orm/tests/contract.rs) inclui as quatro variantes.

## Produtos e etiquetas

Modele a tabela de ligação como entidade. Neste exemplo, `produto_etiqueta.id` é uma chave inteira gerada pelo banco. As colunas `produto_id` e `etiqueta_id` são chaves estrangeiras obrigatórias. Use uma restrição `UNIQUE (produto_id, etiqueta_id)` para impedir que inserções concorrentes criem vínculos duplicados. Índices iniciados por cada chave estrangeira ajudam nas consultas em ambas as direções.

O código abaixo complementa o exemplo anterior. A etiqueta já deve existir. A remoção e a inclusão do vínculo ficam na mesma transação quando o chamador fornece uma transação ativa.

```rust
#[derive(Model, Clone)]
#[arara(table = "etiquetas")]
struct Etiqueta {
    id: i64,
    nome: String,
}

#[derive(Model)]
#[arara(table = "produto_etiqueta")]
struct Vinculo {
    #[arara(generated)]
    id: i64,
    produto_id: i64,
    etiqueta_id: i64,
}

async fn etiquetas(
    db: &dyn Executor, produtos: &[Produto],
) -> Result<Vec<Vec<Etiqueta>>> {
    relation::many_to_many::<Produto, Vinculo, Etiqueta>(
        db, produtos, Vinculo::COL_PRODUTO_ID, Vinculo::COL_ETIQUETA_ID,
    ).await
}

async fn trocar(
    tx: &arara_orm::Transaction, produto: i64, anterior: i64, nova: i64,
) -> Result<Vinculo> {
    relation::detach::<Vinculo>(
        tx, Vinculo::COL_PRODUTO_ID, produto, Vinculo::COL_ETIQUETA_ID, anterior,
    ).await?;
    let vinculo = Vinculo { id: 0, produto_id: produto, etiqueta_id: nova };
    relation::attach(tx, &vinculo).await
}
```

`attach` inclui a linha de ligação com os atributos do modelo. `detach` exige as duas colunas distintas e os dois valores não nulos, e devolve o número de linhas removidas. As tabelas de origem e de destino permanecem intactas.

## Custo e limites

- O modelo carregado como destino deve implementar `Clone`. Para as chaves use tipos correspondentes nas duas pontas, como `i64` e `Option<i64>`. As chaves suportadas são `i32`, `i64`, `String` e [`Uuid`](tipos.md). Para texto, os valores precisam ser idênticos byte a byte nas duas tabelas.
- As consultas usam até 900 chaves distintas por lote. Para 1.801 chaves de origem, `has_many` executa três consultas. Uma lista vazia não envia SQL. `many_to_many` executa uma etapa para os vínculos e outra para os destinos distintos, sem consultar destinos quando não há vínculos.
- As coleções ficam em memória. Pagine a consulta inicial e limite o volume de relações retornadas conforme o caso de uso. As funções respeitam as linhas visíveis ao executor. Um destino que deixa de estar visível entre as duas consultas não aparece na coleção.
- Defina chaves estrangeiras, índices e unicidade nas migrations. Não há persistência automática em cascata, nem chave composta para o modelo pivô. Se duas entidades compartilham um identificador apenas dentro de cada locatário, use chaves globais e o isolamento do banco ou uma consulta explícita com os dois critérios.
