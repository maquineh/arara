# Schema por locatário e paginação

[English](../schema.md) · **Português (Brasil)** · [Todos os guias](README.md)

Use `db.schema("loja_a")?` para obter uma visão do mesmo pool com nomes de tabelas qualificados. O Arara gera SQL como `SELECT ... FROM loja_a.pedidos`. Nenhuma chamada altera o `search_path` ou o `CURRENT_SCHEMA` da conexão. Ao trocar de locatário, crie outra visão a partir de `Database`.

## Escolher o schema a partir de uma permissão

A aplicação deve autorizar o acesso ao locatário antes de consultar o banco. Mapeie a identidade autenticada para uma lista de schemas de confiança. Use nomes canônicos e distintos conforme as regras do banco. A validação sintática de `schema` impede inserir fragmentos SQL no nome, mas não concede nem verifica permissão de negócio. Nunca use um cabeçalho HTTP, subdomínio ou parâmetro de URL diretamente como nome do schema.

```rust
use arara_orm::{Database, Error, Model, Page, Result, Schema};

#[derive(Model)]
#[arara(table = "pedidos")]
pub struct Pedido {
    pub id: i64,
    pub status_pedido: String,
}

pub fn selecionar(db: &Database, autorizado: u32) -> Result<Schema> {
    match autorizado {
        1 => db.schema("loja_a"),
        2 => db.schema("loja_b"),
        _ => Err(Error::Invalid("locatário indisponível")),
    }
}

pub async fn abertos(loja: &Schema, pagina: u64) -> Result<Page<Pedido>> {
    loja.model::<Pedido>()
        .filter("status_pedido", "aberto")
        .order_desc("id")
        .paginate(pagina, 25).await
}

pub async fn aprovar(loja: &Schema, id: i64) -> Result<()> {
    loja.transaction(async |tx| {
        let n = tx.model::<Pedido>().filter("id", id)
            .filter("status_pedido", "aberto")
            .update("status_pedido", "aprovado").await?;
        if n != 1 { return Err(Error::NotFound); }
        Ok(())
    }).await
}
```

Ao usar o framework, troque `arara_orm` por `arara::orm` e inclua `crate_path = "arara::orm"` no atributo de struct. Receba o `Database` compartilhado do Arara no handler, autorize a requisição e procure a visão do schema correspondente.

## O que o escopo cobre

- O identificador tem até 63 bytes, começa por uma letra ASCII e usa apenas letras, algarismos e sublinhado. Modelos que declaram tabela com esquema fixo são rejeitados dentro de `Schema`. Confira os limites da versão do banco.
- Operações de modelo, JOINs, lotes, preloads, cascatas e savepoints herdam o escopo. Subconsultas precisam ser construídas com o mesmo executor.
- SQL manual em `Executor::run` é enviado sem reescrita. Use privilégios mínimos na conexão e controles de acesso do próprio banco para restrições adicionais. Quando cada locatário exige credenciais próprias, configure pools separados.
- Faça o provisionamento e as migrations fora das requisições. O ORM não cria schemas, usuários ou permissões. Após provisionar os schemas, `db.schema("loja_a")?.plan_migration::<Pedido>().await?` consulta o catálogo e `auto_migrate::<Pedido>()` aplica o DDL aditivo no mesmo escopo. Use modelos sem prefixo. Veja o [guia de multi-tenancy](tenants.md). Para migrations versionadas escolha scripts de implantação e históricos adequados ao esquema.

## Página de resultados

`paginate(1, 25)` solicita a primeira página. `page` começa em 1 e `per_page` fica entre 1 e 1.000. O retorno `Page<M>` traz `items`, `page`, `per_page`, `total`, `total_pages`, `has_next()` e `has_previous()`. Um conjunto vazio tem zero páginas. Uma página além do final traz uma lista vazia. Não combine `paginate` com `limit`, `offset` ou bloqueio de linha.

O ORM calcula o total usando os filtros da consulta, inclusive a exclusão lógica. Em seguida busca apenas a página solicitada, exceto quando a contagem já indica que ela está vazia. A ordenação recebe as chaves primárias necessárias para desempate. Alterações concorrentes entre as duas consultas podem mudar o conjunto visível. Para uma visão estável, escolha o isolamento transacional apropriado no banco.

Uma junção 1:N conta cada linha resultante, incluindo as repetições do pai. Para contar pais e trazer filhos em lote, use `preload` antes de `paginate`. No PostgreSQL a página usa LIMIT e OFFSET. No Oracle usa OFFSET e FETCH NEXT.

O [teste de isolamento](../../crates/arara-orm/tests/schema_page.rs) verifica dois schemas no PostgreSQL com a mesma chave e valores diferentes. O teste Oracle usa o schema do usuário de teste e precisa de um usuário com nome SQL simples e permissão de DDL.
