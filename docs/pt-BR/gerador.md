# Gerar um modelo a partir do banco

[English](../gerador.md) · **Português (Brasil)** · [Todos os guias](README.md)

O executável [arara-model](../../crates/arara-orm/src/bin/arara-model.rs) consulta o catálogo para gerar uma struct Rust a partir de uma tabela existente. Os nomes da tabela e do esquema seguem em parâmetros vinculados. O gerador lê metadados, sem consultar as linhas da aplicação ou instalar DDL.

Configure as [variáveis do driver](bancos.md) no processo. Use uma conta com acesso aos metadados do esquema desejado. A saída padrão contém o fonte Rust. As mensagens de erro seguem para a saída de diagnóstico. Se uma coluna falhar na validação, o comando termina com erro sem emitir uma struct parcial.

## Exemplo com PostgreSQL

Defina `ARARA_POSTGRES_URL`. Para testar com a tabela `livros` criada pelas [migrations de exemplo](migrations.md), execute da raiz do workspace.

```sh
cargo run --locked -p arara-orm --bin arara-model -- postgres public.livros --name Livro
```

Resultado para o esquema do exemplo, se instalado em `public`.

```rust
#[derive(Clone, arara_orm::Model)]
#[arara(table = "public.livros")]
pub struct Livro {
    #[arara(primary_key, generated)]
    pub id: i64,
    pub titulo: String,
    pub autor: String,
    pub ano: i32,
}
```

Para consumir o modelo por `arara::orm`, habilite `orm` e o driver na aplicação. A opção `--arara` adapta o atributo `crate_path` e as referências aos tipos do framework. Para salvar o resultado no Bash, primeiro use um diretório temporário e confira o código antes de incorporá-lo ao projeto.

```sh
dir=$(mktemp -d)
cargo run --locked -p arara-orm --bin arara-model -- postgres public.livros --name Livro --arara > "$dir/livro.rs" &&
  rustfmt --edition 2024 "$dir/livro.rs" &&
  cat "$dir/livro.rs"
```

## Exemplo com Oracle

Configure o [Oracle Client](oracle-orm.md), `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD` e `ARARA_ORACLE_DSN`. A primeira chamada usa o esquema atual. A segunda ilustra uma tabela legada fictícia com três colunas de domínio conhecido.

```sh
cargo run --locked -p arara-orm --no-default-features --features oracle --bin arara-model -- oracle livros --name Livro
cargo run --locked -p arara-orm --no-default-features --features oracle --bin arara-model -- oracle app.pessoas --name Pessoa --uuid referencia --bool ativo --json atributos
```

## Opções e limites

| Opção | Efeito |
| --- | --- |
| `--name Livro` | Define um nome Rust em PascalCase. Por padrão, `pedido_item` vira `PedidoItem`. O gerador preserva o plural |
| `--arara` | Usa a reexportação do framework. O padrão é `arara_orm` |
| `--uuid referencia` | Interpreta `RAW(16)` como `Uuid` quando o domínio guarda UUIDs em 16 bytes |
| `--bool ativo` | Interpreta `NUMBER(1,0)` como `bool` quando o domínio só admite 0 e 1 |
| `--json atributos` | Interpreta `VARCHAR2` como `Json` quando o conteúdo segue o [formato do driver](tipos.md) |

As opções de coluna são exclusivas do Oracle e podem ser repetidas para campos diferentes. Confira as restrições reais da coluna antes de ativá-las. O gerador reconhece as restrições de booleano e JSON produzidas pelo AutoMigrate. Sem essas restrições ou opções, mantém `NUMBER(1,0)` como inteiro, `RAW` como bytes e `VARCHAR2` como texto.

- **Esquema.** A entrada `app.livros` gera um modelo vinculado ao esquema. Para escolher o esquema em tempo de execução, gere o modelo com o nome simples e confira a resolução da tabela na conexão. O PostgreSQL usa a tabela visível no caminho de busca, e o Oracle usa o esquema atual.
- **Nomes.** O ORM aceita identificadores SQL simples sem aspas com até 63 bytes, começando por uma letra ASCII. Uma coluna `type` vira `type_` com `#[arara(column = "type")]`. A rotina evita colisão com campos existentes. Colunas virtuais ou que exijam aspas são recusadas.
- **Chaves.** A tabela precisa de uma chave primária simples e não anulável. Colunas de identidade e sequências associadas pelo PostgreSQL usam `generated` somente em uma chave `i64`. Chaves automáticas `int4`, chaves compostas e colunas calculadas exigem revisão manual.
- **Tipos.** A nulabilidade gera `Option<T>`. No PostgreSQL, `uuid` e `jsonb` geram `Uuid` e `Json`. Tipos sem mapeamento seguro, entre eles `timestamptz` e LOBs, interrompem a geração. No Oracle, `DATE` e `TIMESTAMP` até seis casas geram `NaiveDateTime`. Observe a precisão efetiva da coluna ao escrever.
- **Números.** No Oracle, inteiros com até nove dígitos usam `i32` e de dez a dezenove usam `i64`. Para identidade a chave usa `i64`. Confira os extremos de `NUMBER(19)` e o intervalo de identidades sem precisão declarada. `Decimal` cobre frações e números de até 28 dígitos e escala entre 0 e 28. Em `numeric` ou `NUMBER` sem limites declarados, confira se os valores reais cabem no tipo. O gerador inclui avisos no código para esses casos.
- **Revisão.** Os modelos gerados representam as colunas persistidas. Adicione manualmente relações, hooks, tratamento de defaults e exclusão lógica. Teste as gravações em esquema descartável. Revise qualquer plano do [AutoMigrate](automigrate.md) antes de aplicá-lo em uma base legada.

## Testes

O primeiro comando roda sem banco. Os demais criam e removem `aorm_gen4` e exigem esquema descartável, permissão de DDL e a variável de confirmação. Para PostgreSQL, use uma conexão cujo esquema de criação seja `public`.

```sh
cargo test --locked -p arara-orm --all-features --bin arara-model
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --bin arara-model -- --ignored postgres
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --bin arara-model -- --ignored oracle
```

## Referências

- [PostgreSQL, atributos do catálogo](https://www.postgresql.org/docs/current/catalog-pg-attribute.html) e [funções de metadados](https://www.postgresql.org/docs/current/functions-info.html)
- [Oracle, ALL_TAB_COLS](https://docs.oracle.com/en/database/oracle/oracle-database/19/refrn/ALL_TAB_COLS.html), [ALL_CONSTRAINTS](https://docs.oracle.com/en/database/oracle/oracle-database/19/refrn/ALL_CONSTRAINTS.html) e [palavras reservadas](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/Oracle-SQL-Reserved-Words.html)
