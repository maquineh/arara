# UUID e JSON no Arara ORM 0.4

[English](../tipos.md) · **Português (Brasil)** · [Todos os guias](README.md)

Use `arara_orm::Uuid` e `arara_orm::Json`. Os dois são reexportações de `uuid::Uuid` e `serde_json::Value`. Ao usar o framework, prefira `arara::orm::Json` ou um alias como `JsonDocumento`. O tipo `arara::Json` do servidor HTTP representa o corpo de uma requisição ou resposta.

| Campo Rust | PostgreSQL | Oracle 19c |
| --- | --- | --- |
| `Uuid` | UUID nativo | RAW(16) com 16 bytes em ordem de rede |
| `Option<Uuid>` | UUID ou NULL | RAW(16) ou NULL |
| `Json` | JSONB | VARCHAR2(4000 BYTE) com validação de documento |
| `Option<Json>` | JSONB ou NULL | VARCHAR2(4000 BYTE) ou NULL |

## Modelo e operações

O exemplo usa um identificador constante apenas para facilitar a leitura. Forneça um UUID único por registro. Para usar `Uuid::new_v4()`, habilite a feature `v4` da dependência `uuid` na aplicação. O atributo `#[arara(generated)]` continua reservado à chave `i64` gerada pelo banco. UUID pode ser chave primária, estrangeira ou campo comum. O ORM rejeita JSON como chave primária.

```rust
use arara_orm::{Database, Error, Json, Model, Result, Uuid};

#[derive(Model, Clone)]
#[arara(table = "eventos")]
pub struct Evento {
    id: Uuid,
    origem_id: Option<Uuid>,
    dados: Option<Json>,
}

pub async fn registrar(db: &Database, dados: Json) -> Result<Evento> {
    let id = Uuid::from_u128(0x33457788_4321_4099_8012_ef10423100cb);
    db.transaction(async |tx| {
        let novo = Evento { id, origem_id: None, dados: Some(dados) };
        tx.model::<Evento>().create(&novo).await?;
        tx.model::<Evento>().get(id).await?.ok_or(Error::NotFound)
    }).await
}
```

Prepare a tabela com [AutoMigrate](automigrate.md) ou por migration antes de executar a função. Para criar um objeto JSON com `serde_json::json!({"estado": "AM"})`, inclua `serde_json = "1"` entre as dependências do seu projeto.

## Valores ausentes

`None::<Json>` grava SQL NULL. Já `Some(Json::Null)` grava o valor JSON `null`. Um campo obrigatório `Json` aceita este último valor.

| Expressão | Linhas selecionadas |
| --- | --- |
| `filter("dados", None::<Json>)` | Coluna com SQL NULL |
| `filter("dados", Json::Null)` | Documento JSON nulo |
| `filter("origem_id", id)` | Chave UUID igual ao parâmetro tipado |

O ORM recusa strings no lugar de UUID ou de JSON. Converta uma chave textual com `Uuid::parse_str`. Para interpretar texto JSON, use `serde_json::from_str::<Json>`. `Json::from(texto)` cria uma string JSON.

## Diferenças entre os bancos

- O PostgreSQL aceita todos os tipos de raiz de `serde_json::Value`, inclusive escalares. O banco usa os operadores de comparação de JSONB. A aplicação precisa observar os limites do [tipo JSONB](https://www.postgresql.org/docs/current/datatype-json.html), inclusive a restrição a caracteres nulos.
- O Oracle usa `RAW(16)` para UUID. O driver vincula os bytes diretamente e recusa leituras com tamanho diferente de 16. A tabela criada pelo ORM usa `CHECK (LENGTH(RAWTOHEX(id)) = 32)`. Bancos existentes com outra ordem de bytes precisam de uma conversão explícita.
- O perfil Oracle desta versão aceita na raiz objetos, arrays e o literal `null`. Strings, booleanos e números são permitidos dentro de objetos e arrays. No Oracle 19c o teste `IS JSON` não cobre escalares na raiz. O ORM usa `CHECK (dados IS JSON STRICT OR dados = 'null')`. O verificador do catálogo reconhece esse formato em uma coluna VARCHAR2 de 4.000 bytes. Uma coluna de texto genérica exige revisão de schema.
- O limite Oracle é de **4.000 bytes** da representação compacta em UTF-8. O ORM rejeita um documento maior antes de enviá-lo. Use um banco com AL32UTF8 para preservar caracteres Unicode e manter o mesmo cálculo de tamanho. Para LOBs ou o tipo JSON nativo de outra versão do Oracle, use SQL específico do driver.
- No Oracle, a igualdade de documentos compara o texto persistido. Espaços e ordem dos campos de um documento escrito por outra aplicação podem alterar o resultado. Para consultas portáveis, use colunas tipadas para chaves de busca, índices e relações. O construtor de consultas não traduz caminhos ou operadores JSON entre dialetos.

## Verificação

Os [testes de tipos](../../crates/arara-orm/tests/types.rs) exercitam o mapeamento, a distinção entre nulos, a criação de tabela, relações por UUID e operações em lote. Use os testes externos somente com um esquema descartável e sem a tabela `aorm_documentos4`. A execução contra um servidor Oracle ainda requer homologação.

```sh
cargo test --locked -p arara-orm --all-features --test types
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --all-features --test types -- --ignored postgres
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --test types -- --ignored oracle
```

## Referências

- [Oracle 19c, IS JSON](https://docs.oracle.com/en/database/oracle/oracle-database/19/adjsn/conditions-is-json-and-is-not-json.html)
- [Oracle 19c, ALL_JSON_COLUMNS e a condição OR](https://docs.oracle.com/en/database/oracle/oracle-database/19/refrn/ALL_JSON_COLUMNS.html)
- [Oracle 21c, compatibilidade de escalares na raiz](https://docs.oracle.com/en/database/oracle/oracle-database/21/adjsn/json-in-oracle-database.html)
- [Oracle 19c, RAWTOHEX](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/RAWTOHEX.html)
