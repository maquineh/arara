# PostgreSQL e Oracle

[English](../bancos.md) · **Português (Brasil)** · [Todos os guias](README.md)

Os dois providers usam SQL parametrizado, pools independentes e transações locais. Ative só as features necessárias. Crie cada pool durante a inicialização e compartilhe o handle com `clone()` nas rotas. A inicialização verifica a conexão com `ping()`.

| Operação | PostgreSQL | Oracle |
|---|---|---|
| Inicializar | `Postgres::from_env().await?` | `Oracle::from_env().await?` |
| Consultar | `db.query_one(sql, &[&id]).await?` | `db.read(move \|c\| c.query_one::<String>(sql, &[&id])).await?` |
| Vincular valores | `$1`, `$2` | `:1`, `:2` ou nomes em `execute_named` |
| Transação | Closure assíncrona | Closure síncrona em `spawn_blocking` |
| Diagnóstico | SQLSTATE em `DbError::Postgres` | Códigos OCI e DPI em `DbError::Oracle` |

## Primeira execução

Injete as variáveis no processo pelo gerenciador de segredos do ambiente. Os exemplos abaixo usam nomes fictícios. Proteja as credenciais da URL do PostgreSQL com codificação percentual para os caracteres reservados. Evite registrar a URL, a senha e os valores vinculados às consultas.

**PostgreSQL.** Configure `ARARA_POSTGRES_URL` no formato `postgresql://usuario:senha@db.example:5432/app?sslmode=require`. No Linux, a compilação do TLS nativo costuma exigir os pacotes `libssl-dev` e `pkg-config`. Quando houver uma CA privada, indique o caminho de um certificado PEM em `ARARA_POSTGRES_CA`.

```sh
cargo run --locked --features postgres --example postgres
# Em outro terminal
curl http://127.0.0.1:3101/dobro/21
```

O provider eleva `sslmode=prefer` para `require` e usa a validação da cadeia e do nome pelo TLS nativo. A opção explícita `sslmode=disable` só é aceita em IP de loopback ou socket Unix, sem CA adicional. Para um banco local de desenvolvimento use, por exemplo, `postgresql://usuario:senha@127.0.0.1:5432/app?sslmode=disable`. A configuração rejeita `hostaddr` para evitar a substituição do endereço validado. O pool executa a limpeza da sessão do Deadpool ao reutilizar uma conexão.

**Oracle.** Instale o Oracle Client ou Instant Client Basic 19c ou posterior, da mesma arquitetura do executável. Ajuste a busca das bibliotecas nativas antes de iniciar o processo. O erro `DPI-1047` indica que o carregamento do cliente falhou. Defina `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD` e `ARARA_ORACLE_DSN`. Use o nome de serviço, por exemplo `tcps://oracle.example:2484/APP_PDB`. Configure a confiança no certificado e o wallet exigido pela sua instalação no Oracle Net, apontando `TNS_ADMIN` para a pasta de configuração.

```sh
cargo run --locked --features oracle --example oracle
# Em outro terminal
curl http://127.0.0.1:3102/dobro/21
```

A DSN aceita um host DNS ou IPv4, porta explícita e serviço. O provider acrescenta os parâmetros de timeout e verificação de nome do certificado em TCPS. A única exceção para TCP simples é `tcp://127.0.0.1:1521/FREEPDB1` com a porta e o serviço do seu ambiente local. Esta versão não interpreta aliases TNS, listas de hosts, descritores completos ou parâmetros extras na DSN. Ao usar sessões reaproveitadas, evite alterar estado global com `ALTER SESSION`, pacotes com estado ou contextos de segurança persistentes entre requisições.

Cada exemplo responde `{"resultado":42}` para a chamada mostrada e dispensa tabelas prévias. Para compilar só a parte HTTP com os dois bancos, execute `cargo check --locked --no-default-features --features postgres,oracle`.

## Limites

Escolha o prefixo `ARARA_POSTGRES_` ou `ARARA_ORACLE_` e acrescente os sufixos da tabela. Também é possível passar um `PoolOptions` diretamente a `connect`. Um pool por réplica com oito conexões pode consumir até quarenta conexões em cinco réplicas.

| Sufixo | Padrão | Aplicação |
|---|---:|---|
| `MAX_CONNECTIONS` | 8 | Limite de conexões por pool. No Oracle também limita o número de trabalhos bloqueantes admitidos. |
| `WAIT_MS` | 5000 | Aquisição no PostgreSQL e fila do semáforo no Oracle. O Oracle também usa esse valor para o timeout de conexão, arredondado para segundos. |
| `QUERY_MS` | 15000 | Comando e tempo ocioso dentro da transação no PostgreSQL. Cada ida e volta de rede no Oracle. |

Os limites devem ser positivos. O Oracle pode fazer várias chamadas de rede na mesma consulta. Os limites individuais não representam o tempo total de uma requisição. Um cancelamento HTTP pode coincidir com um commit já iniciado. Em uma falha de comunicação, confira o resultado antes de repetir uma escrita ou use uma chave de idempotência.

## Escrita transacional

Os exemplos seguintes supõem uma tabela `produtos` com colunas inteiras `id` e `estoque`. O desconto usa uma condição atômica para evitar estoque negativo. A closure devolve `Err` quando não pode concluir a operação. O provider executa rollback nesse caso e commit em caso de sucesso.

```rust
use arara::db::{DbError, DbResult, Postgres};

async fn baixar_pg(db: &Postgres, id: i32) -> DbResult<()> {
    db.transaction(async move |tx| {
        let sql = "UPDATE produtos SET estoque = estoque - 1 WHERE id = $1 AND estoque > 0";
        if tx.execute(sql, &[&id]).await? != 1 {
            return Err(DbError::Aborted);
        }
        Ok(())
    }).await
}
```

```rust
use arara::db::{DbError, DbResult, Oracle};

async fn baixar_ora(db: &Oracle, id: i32) -> DbResult<()> {
    db.transaction(move |tx| {
        let sql = "UPDATE produtos SET estoque = estoque - 1 WHERE id = :id AND estoque > 0";
        if tx.execute_named(sql, &[("id", &id)])? != 1 {
            return Err(DbError::Aborted);
        }
        Ok(())
    }).await
}
```

Use sempre a conexão da closure para os comandos da mesma transação. Propague os erros com `?`. O PostgreSQL também oferece `db.execute` para uma instrução isolada. No Oracle, mantenha DDL e PL/SQL que faz commit fora das unidades de trabalho com DML reversível. O método `read` abre uma transação Oracle somente leitura e finaliza com rollback.

Use `query_opt` para zero ou uma linha, `query_one` para uma e `query` para várias. Como `query` carrega o resultado inteiro, aplique filtros e paginação no banco. Prefira `row.try_get(...)?` em PostgreSQL. No Oracle, solicite um tipo ou uma tupla, por exemplo `c.query::<(i32, String)>(sql, &[&id])`. Os parâmetros vinculados representam valores. Escolha identificadores SQL e ordenação a partir de uma lista fixa da aplicação.

## Verificação

```sh
cargo test --locked -p arara-db --all-features --lib
cargo test --locked --no-default-features --features postgres --test databases -- --ignored postgres_live
cargo test --locked --no-default-features --features oracle --test databases -- --ignored oracle_live
```

A primeira linha roda sem servidor. As demais usam as variáveis de conexão descritas acima. Execute somente em bancos de teste descartáveis, com permissão para criar e remover tabelas e, no Oracle, quota de tablespace. Cada teste de escrita gera uma tabela de nome aleatório e a remove ao concluir. Uma interrupção durante o teste pode deixar uma tabela `arara_t_*`. A verificação de limites no PostgreSQL chama `pg_sleep` e espera cancelamento pelo servidor.

## Referências

- [Configuração do tokio-postgres](https://docs.rs/tokio-postgres/latest/tokio_postgres/config/struct.Config.html) e [TLS nativo](https://docs.rs/postgres-native-tls/latest/postgres_native_tls/).
- [Reciclagem das conexões no Deadpool](https://docs.rs/deadpool-postgres/0.14.2/deadpool_postgres/enum.RecyclingMethod.html) e [limites de sessão do PostgreSQL](https://www.postgresql.org/docs/current/runtime-config-client.html).
- [Cliente Oracle e ODPI-C](https://oracle.github.io/odpi/doc/installation.html), [Easy Connect Plus](https://docs.oracle.com/en/database/oracle/oracle-database/19/admqs/configuring-the-network-environment.html) e [TLS no Oracle 19c](https://docs.oracle.com/en/database/oracle/oracle-database/19/dbseg/about-configuring-tls-oracle-database.html).
- [Sessões e chamadas do driver Rust para Oracle](https://docs.rs/oracle/0.6.3/oracle/struct.Connection.html).
