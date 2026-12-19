# Arara ORM com Oracle

[English](../oracle-orm.md) · **Português (Brasil)** · [Todos os guias](README.md)

O executor Oracle usa o pool de `arara-db`. O driver OCI executa consultas e conversões na tarefa bloqueante da sessão. Uma transação conserva a mesma conexão até a confirmação ou reversão. Um serviço pode usar apenas os crates de banco e ORM, sem carregar o servidor web.

## Configuração e teste de leitura

1. Configure o Oracle Client ou Instant Client Basic 19c ou posterior da mesma arquitetura da aplicação. Confira a biblioteca nativa e a configuração do Oracle Net no processo que executará o teste.
2. Injete `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD` e `ARARA_ORACLE_DSN` conforme o [guia de bancos](bancos.md). Para TCPS, use o nome de serviço e a cadeia de confiança do ambiente. Um exemplo de formato é `tcps://oracle.example.org:2484/APP_PDB`.
3. A partir do workspace, execute os testes do adaptador e, com as credenciais do ambiente, a consulta de leitura.

```sh
cargo test --locked -p arara-orm --no-default-features --features oracle --lib ora::tests
cargo test --locked -p arara-orm --no-default-features --features oracle --lib oracle_values_live -- --ignored
```

A primeira linha verifica os mapeamentos locais. A segunda executa um único `SELECT` em `DUAL` e confere o retorno das dez famílias de tipos, inclusive Unicode, nulos e valores maiores que a precisão inteira de um `f64`. Ela dispensa privilégio para criar tabelas. A validação de CRUD e migrations requer outro teste em esquema descartável com DDL e quota.

## Mapeamento

| Tipo Rust | Coluna Oracle sugerida | Comportamento |
| --- | --- | --- |
| `i64` | `NUMBER(19,0)` | Valor dentro do intervalo de um inteiro assinado de 64 bits. |
| `i32` | `NUMBER(10,0)` | Valor dentro do intervalo de um inteiro assinado de 32 bits. |
| `bool` | `NUMBER(1,0)` | Use uma restrição para aceitar apenas 0 e 1. Outros valores geram erro de leitura. |
| `String` | `VARCHAR2(n CHAR)` | Valide o conjunto de caracteres da base para textos Unicode. |
| `Vec<u8>` | `RAW(n)` | Transmite bytes diretamente, inclusive o byte zero. |
| `Decimal` | `NUMBER(p,s)` | Bind numérico por dígitos decimais. A leitura exige um valor representável por `rust_decimal`. |
| `f64` | `BINARY_DOUBLE` | Rejeita NaN e infinito na entrada. |
| `NaiveDateTime` | `TIMESTAMP(6)` | Sem fuso, com precisão de microssegundos. Aceita também leitura de `DATE`. |
| [`Uuid`](tipos.md) | RAW(16) | Exige 16 bytes em ordem de rede |
| [`Json`](tipos.md) | VARCHAR2(4000 BYTE) | Aceita objeto, array ou literal JSON null na raiz |
| `Option<T>` | Coluna anulável do tipo correspondente | `None` produz um parâmetro NULL tipado. |

O Oracle trata uma cadeia de comprimento zero como NULL. Para evitar perda silenciosa, o adaptador rejeita texto vazio e vetor de bytes vazio em binds. Use `None` para ausência e predicados de nulidade para consultas. As colunas devem respeitar os limites do serviço, do conjunto de caracteres e de `MAX_STRING_SIZE`. A API de valores binários usa RAW e não faz streaming de LOBs.

O envio de `Decimal` usa o tipo Oracle NUMBER com dígitos em formato decimal. O driver transmite esse valor ao OCI sem convertê-lo em ponto flutuante. A leitura usa `Decimal::from_str_exact`. Escolha precisão e escala adequadas antes de gravar, pois uma coluna com escala menor pode arredondar o valor no próprio servidor. Para horários, combine uma convenção de fuso na aplicação. O adaptador recusa colunas com fuso mapeadas para um horário sem fuso.

## Identidade e transações

Para uma chave `i64` gerada pela base, o ORM usa o parâmetro de saída na última posição da instrução.

```sql
INSERT INTO produtos (nome, preco) VALUES (:1, :2) RETURNING id INTO :3
```

O driver exige uma única linha afetada e lê o ID no mesmo statement. Para SQL manual, os parâmetros seguem a ordem em que aparecem na instrução. O sinal de dois-pontos com o número identifica um bind. Não acrescente o separador de comando do SQL*Plus a um comando SQL simples enviado ao OCI.

Reserve as transações comuns para operações DML reversíveis. O Oracle confirma a transação antes de um DDL sintaticamente válido e novamente após um DDL bem-sucedido. Execute migrations em etapa própria. Se o histórico marcar uma versão como `dirty_up` ou `dirty_down`, confira os objetos e o histórico antes de recuperar a execução. Um rollback não desfaz o DDL já confirmado.

## Referências

- [Oracle Database 19c, valores nulos](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/Nulls.html)
- [Oracle Database 19c, COMMIT e DDL](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/COMMIT.html)
- [Driver Oracle 0.6.3, ToSql](https://docs.rs/oracle/0.6.3/oracle/sql_type/trait.ToSql.html) e [Statement::returned_values](https://docs.rs/oracle/0.6.3/oracle/struct.Statement.html#method.returned_values)
- [Conversão decimal exata](https://docs.rs/rust_decimal/latest/rust_decimal/struct.Decimal.html#method.from_str_exact)
