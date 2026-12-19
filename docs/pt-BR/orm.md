# Arara ORM 0.4.x

[English](../orm.md) · **Português (Brasil)** · [Todos os guias](README.md)

Biblioteca Rust assíncrona com API encadeada inspirada no GORM. O modelo é uma struct Rust. O construtor de consultas valida as colunas e produz SQL parametrizado para PostgreSQL ou Oracle. Crie um pool na inicialização e compartilhe um clone de `Database` por tarefa.

O Arara 1.0 inclui o ORM 0.4.1. O exemplo de caminho abaixo usa a distribuição independente 0.4.0, com a mesma organização de pastas. Se o framework estiver na pasta `arara`, use `../arara/crates/arara-orm` a partir de um projeto vizinho.

## Consultas, associações e bancos existentes

Na versão 0.4 consulte os guias de [JOIN e subconsulta](joins.md), [paginação e schema por locatário](schema.md), [savepoints](savepoints.md), [gravação em cascata](cascata.md), [UUID e JSON](tipos.md), [telemetria](telemetria.md) e [geração de modelo a partir de tabela](gerador.md).

## Adoção do ORM

Veja o [catálogo executável](catalogo.md) para usar os cinco recursos em conjunto. Os modelos existentes podem receber os recursos individualmente.

1. Teste o novo binário com o esquema atual. A macro `Model` mantém as convenções da v0.2. Se implementar `Model` manualmente, `SOFT_DELETE` e `HOOKS` possuem valor padrão `None`.
2. Para criar tabelas ou incluir campos opcionais, confira o SQL com [`plan_migration`](automigrate.md). Em ambientes com controle de versão, registre a mudança em uma nova migration e mantenha as versões antigas intactas. Se usar `auto_migrate` diretamente, execute-o em uma etapa própria de implantação.
3. Para [exclusão lógica e hooks](ciclo.md), declare `#[arara(soft_delete)]` no campo e `#[arara(table = "itens", hooks)]` no modelo conforme necessário. Leitores antigos ignoram a data de exclusão. Alinhe relatórios e SQL manual antes de ativar a funcionalidade.
4. Para [escritas em lotes](lotes.md), use uma consulta nova sem filtros. Para [relações aninhadas](preload.md), combine `Preload::new()` e os métodos com sufixo `_with`. Os atalhos da v0.2 continuam disponíveis.

## Como usar sem o servidor HTTP

A distribuição contém três crates. Mantenha os três diretórios irmãos quando copiar o projeto. O ORM depende de `arara-db` e `arara-orm-derive`. Ele pode ser usado em ferramentas de terminal, workers Tokio ou outros frameworks.

| Crate | Função |
| --- | --- |
| `arara-db` | Pools, TLS, parâmetros, transações de baixo nível e limites de conexão |
| `arara-orm-derive` | Macro de compilação para mapear modelos e validar nomes de colunas |
| `arara-orm` | Consultas, transações, relações, migrations e os executáveis `arara-migrate` e `arara-model` |

Para um projeto Rust ao lado da distribuição independente, adicione a dependência abaixo. Ajuste o caminho se extrair a pasta em outro local. Para Oracle, substitua `postgres` por `oracle`. Também é possível habilitar os dois drivers no mesmo binário.

```toml
[dependencies]
arara-orm = { path = "../arara-orm-v0.4.0/crates/arara-orm", default-features = false, features = ["postgres"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

## Primeiro teste com PostgreSQL

Em um esquema de desenvolvimento descartável, defina `ARARA_POSTGRES_URL` e, para certificado privado, `ARARA_POSTGRES_CA`. Consulte o [guia de conexão](bancos.md). Na raiz de qualquer uma das distribuições, rode os comandos a seguir.

```sh
cargo run --locked -p arara-orm --bin arara-migrate -- postgres ./migrations status
cargo run --locked -p arara-orm --bin arara-migrate -- postgres ./migrations up
cargo run --locked -p arara-orm --example livros -- postgres
```

O primeiro comando mostra as versões pendentes. O segundo cria a tabela `livros` e o índice por autor. O terceiro cria um livro, lê com bloqueio, atualiza o ano, verifica o resultado, remove o registro e reverte a transação de demonstração. As estruturas criadas pela migration permanecem. A geração de IDs pode avançar mesmo com rollback.

## Primeiro teste com Oracle

Configure o Oracle Client, `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD` e `ARARA_ORACLE_DSN`. Use o [teste de leitura em DUAL](oracle-orm.md) antes de aplicar migrations. O exemplo usa tabelas com IDENTITY, paginação e colunas compatíveis com o Oracle 19c. A execução contra um servidor Oracle ainda precisa de homologação.

```sh
cargo run --locked -p arara-orm --no-default-features --features oracle --bin arara-migrate -- oracle ./migrations status
cargo run --locked -p arara-orm --no-default-features --features oracle --bin arara-migrate -- oracle ./migrations up
cargo run --locked -p arara-orm --no-default-features --features oracle --example livros -- oracle
```

## Modelo, leitura e escrita

```rust
use arara_orm::{Database, Error, Model, Op, Result, db::Postgres};

#[derive(Model, Clone, Debug)]
#[arara(table = "livros")]
struct Livro {
    #[arara(generated)]
    id: i64,
    titulo: String,
    autor: String,
    ano: i32,
}

#[tokio::main]
async fn main() -> Result<()> {
    let db = Database::from_postgres(Postgres::from_env().await?);
    let inserido = db.model::<Livro>().create(&Livro {
        id: 0,
        titulo: "Ventos do Amazonas".into(),
        autor: "Autora de exemplo".into(),
        ano: 2025,
    }).await?;

    let livros = db.model::<Livro>()
        .filter(Livro::COL_AUTOR, "Autora de exemplo")
        .filter_op(Livro::COL_ANO, Op::Ge, 2020)
        .order_desc(Livro::COL_ANO)
        .limit(10)
        .find().await?;
    println!("{} livros na página", livros.len());

    db.transaction(async |tx| {
        let mut livro = tx.model::<Livro>().for_update().get(inserido.id)
            .await?.ok_or(Error::NotFound)?;
        livro.ano = 2026;
        tx.model::<Livro>().save(&livro).await?;
        Ok(())
    }).await?;

    db.model::<Livro>().filter("id", inserido.id).delete().await?;
    Ok(())
}
```

Para Oracle, use `Database::from_oracle(arara_orm::db::Oracle::from_env().await?)`. O restante dessa operação é igual. Quando consumir via framework, importe de `arara::orm` e use `#[arara(table = "livros", crate_path = "arara::orm")]`.

### Convenções de modelo

- Declare a tabela explicitamente com `#[arara(table = "schema.tabela")]` ou apenas o nome dela. A macro aceita structs com campos nomeados, sem parâmetros genéricos e com uma única chave de identificação.
- O campo Rust `id` é a chave por convenção. Para outro campo use `#[arara(primary_key)]`. Chaves não aceitam `Option`. Se a coluna for uma identidade gerada no banco, marque-a com `#[arara(generated)]` e use `i64`. O INSERT ignora o valor informado para essa chave e devolve o ID pelo próprio statement.
- `#[arara(column = "nome_sql")]` renomeia a coluna. As constantes `COL_NOME_DO_CAMPO` contêm os nomes físicos. `#[arara(skip)]` ignora o campo para escrita e usa `Default` na leitura. É a opção indicada para campos de relacionamento.
- Use identificadores SQL simples, sem aspas, até 63 bytes por segmento. Não use palavras reservadas ou nomes que dependam da preservação de maiúsculas por aspas. Verifique eventuais limites menores em bases antigas.

| Rust | PostgreSQL | Oracle |
| --- | --- | --- |
| `i32` ou `i64` | INTEGER ou BIGINT | NUMBER(10) ou NUMBER(19) no intervalo Rust |
| `String` | TEXT ou VARCHAR | VARCHAR2 |
| `bool` | BOOLEAN | NUMBER(1) com 0 ou 1 |
| `arara_orm::Decimal` | NUMERIC(p,s) | NUMBER(p,s) |
| `arara_orm::NaiveDateTime` | TIMESTAMP(6) | TIMESTAMP(6) |
| `f64` | DOUBLE PRECISION | BINARY_DOUBLE |
| `Vec<u8>` | BYTEA | RAW |
| `Uuid` | UUID | RAW(16) |
| `Json` | JSONB | VARCHAR2(4000 BYTE) com CHECK |
| `Option<T>` | Coluna anulável | Coluna anulável |

Use `Decimal` para valores monetários que exigem precisão exata. Defina precisão e escala compatíveis com os dados e valide o arredondamento no domínio. Os timestamps representam horários sem fuso, com até seis casas de segundo. O driver Oracle recusa texto e binário vazios para evitar conversão silenciosa para NULL.

### Consultas e proteções

| Método | Semântica |
| --- | --- |
| `create(&item)` | INSERT, retorna o modelo enviado com a chave gerada. Releia para obter alterações de triggers ou outros defaults |
| `get(id)`, `first()` | Devolvem `Option<M>`. A primeira busca pela chave e a segunda usa limite de um registro |
| `find()`, `count()` | Lista modelos ou conta todas as linhas filtradas antes da paginação |
| `filter`, `filter_op`, `filter_in` | Combinam comparações com AND. Os operadores incluem Eq, Ne, Gt, Ge, Lt, Le e Like |
| `order_by`, `order_desc`, `limit`, `offset` | Paginação estável com desempate pela chave primária |
| `project(&["id","titulo"])`, `pluck::<String>("autor")` | Selecionam colunas em ordem ou devolvem uma lista de valores tipados |
| `save(&item)` | Atualiza as colunas editáveis, preservando a chave e o marcador de exclusão. Devolve zero se o registro não existir. Não cria registros implicitamente |
| `update("ano", 2026)`, `updates(&[("ano", 2026.into())])` | Atualizam apenas as colunas informadas |
| `delete()` | Exclusão lógica com `soft_delete` ou física nos demais modelos |
| `select_sql()`, `insert_sql`, `update_sql`, `delete_sql()` | Inspecionam SQL e binds sem executar |

`update`, `updates`, `delete`, `restore` e `force_delete` rejeitam consultas sem filtro com `Error::MissingFilter`. Uma alteração global exige `allow_all()`. Não há UPDATE ou DELETE com paginação, ordenação ou bloqueio no builder. A lista vazia de um filtro IN produz um predicado sempre falso. Cada IN aceita até mil valores. Para filtrar NULL, use `filter("nota", None::<String>)` em uma coluna opcional. Os filtros recebem os tipos do banco. As conversões entre inteiros conferem o intervalo.

Os identificadores vêm do mapeamento. Os valores seguem em binds separados, inclusive em paginação. Para SQL específico, `Executor::run(Statement::new(sql, params, columns))` recebe os tipos esperados em ordem. Deixe `columns` vazio para uma escrita sem retorno. O SQL bruto exige revisão do chamador. Nunca concatene entradas do consumidor no SQL.

### Transações

`db.transaction(async |tx| { ... })` confirma ao obter `Ok` e pede rollback em `Err`. A alternativa manual usa `db.begin().await?`, `tx.commit().await?` e `tx.rollback().await?`. Os comandos de `tx` são serializados na mesma conexão. Use `tx.model` dentro da unidade de trabalho. Uma consulta por `db.model` ainda usa o pool e fica fora da transação.

Uma falha do executor encerra a transação e impede um commit posterior. Propague também os erros de validação local com `?`. Descartar o handle sem pedir commit sinaliza rollback assíncrono. Quando é preciso aguardar a conclusão, use rollback explícito. Falhas de comunicação durante o commit podem deixar o resultado desconhecido. Use uma referência única ao repetir uma operação.

Use `tx.model::<Livro>().for_update().get(id)` para ler e alterar sob bloqueio. No Oracle, não combine esse bloqueio com paginação ou `first()`. Mantenha DDL separado do DML transacional. As migrations Oracle registram execuções interrompidas para reconciliação. Use [savepoints](savepoints.md) para transações aninhadas na mesma conexão. Não há transações distribuídas.

## Próximas referências

- [CLI, API de migrations e recuperação de falhas](migrations.md)
- [Relações, preloads e tabelas de ligação](relacionamentos.md)
- [Contrato de integração executável nas duas bases](../../crates/arara-orm/tests/contract.rs)
- [Documentação Oracle sobre DDL](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/COMMIT.html) e [paginação](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/SELECT.html)
- [PostgreSQL RETURNING](https://www.postgresql.org/docs/current/dml-returning.html)
- [Referência de transações GORM](https://gorm.io/docs/transactions.html)
