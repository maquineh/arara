# Vínculos de identidade no PostgreSQL e no Oracle

[English](../identidades-sql.md) · **Português (Brasil)** · [Todos os guias](README.md)

Com a feature `auth` e o driver escolhido, `arara::db::Postgres` e `arara::db::Oracle` implementam `arara::auth::IdentityStore`. Uma cópia do provider compartilha o pool da aplicação. Escolha um único banco de identidades por instalação e use a mesma chave HMAC em todas as instâncias. Trocar a chave sem migrar os vínculos fará os usuários parecerem novos no próximo login.

## Instalação

1. Configure o driver conforme [Bancos de dados](bancos.md). Use um esquema de teste exclusivo para validar a instalação.
2. Execute uma única vez o script do seu banco, com a credencial de migração. Os scripts criam a tabela e seus índices de unicidade. Não há DDL no login.
3. Garanta que a aplicação resolva o nome `arara_identities` no esquema correto. No PostgreSQL, fixe o `search_path` em esquemas de confiança. No Oracle, use o esquema configurado ou um sinônimo privado. Conceda à aplicação apenas `SELECT` e `INSERT` nessa tabela e os privilégios necessários para conexão e acesso ao esquema.
4. Crie o pool uma vez na inicialização. Passe o provider ao componente de autenticação como repositório. Os vínculos persistem entre reinícios. A tabela não guarda as sessões HTTP.

O exemplo usa as features `auth` e `postgres`. Para o Oracle, habilite `oracle` e troque `Postgres` por `Oracle`.

```rust
use arara::{auth::{Auth, Provider}, db::Postgres};

async fn authentication(key: [u8; 32]) -> Result<Auth, Box<dyn std::error::Error>> {
    let pool = Postgres::from_env().await?;
    let google = Provider::google(
        &std::env::var("GOOGLE_CLIENT_ID")?,
        &std::env::var("GOOGLE_CLIENT_SECRET")?,
    );
    let origin = std::env::var("APP_ORIGIN")?;
    Ok(Auth::builder(&origin, key, pool).provider(google).build()?)
}
```

### PostgreSQL

Em uma sessão do psql conectada ao banco de destino, a partir da raiz do projeto, execute o comando abaixo. A opção interrompe o script no primeiro erro.

```psql
\set ON_ERROR_STOP on
\i sql/postgres.sql
```

### Oracle

Em uma sessão do SQL*Plus conectada ao esquema de destino, a partir da raiz do projeto, execute o script abaixo.

```sql
@sql/oracle.sql
```

## Dados e concorrência

| Campo | Conteúdo | Limite |
| --- | --- | --- |
| `issuer` | Identificador exato do emissor configurado | 512 bytes |
| `subject_key` | HMAC codificado em Base64 URL sem preenchimento | 43 bytes |
| `user_id` | Identificador aleatório da conta local | 43 bytes |

O repositório não armazena CPF, e-mail, tokens do provedor ou segredo do cliente. Os valores continuam sendo identificadores pseudônimos. Restrinja o acesso aos dados e aos backups. No PostgreSQL, a ordenação `"C"` preserva diferenças de caixa. No Oracle, as colunas `RAW` armazenam os bytes originais e evitam conversões de texto.

A chave primária impede que duas contas reivindiquem o mesmo par de emissor e sujeito. A outra restrição única admite apenas uma identidade de cada emissor por conta. O primeiro login cria o identificador da conta. Para adicionar outra identidade, a conta precisa existir. O destino vem da sessão autenticada. Um cliente HTTP nunca deve poder escolher o `user_id` diretamente.

Uma corrida entre logins equivalentes devolve o mesmo dono. Uma tentativa de transferir uma identidade existente gera `StoreError::Conflict`. Em caso de disputa, o PostgreSQL usa `ON CONFLICT DO NOTHING` seguido de outra leitura e o Oracle trata `ORA-00001` na transação antes da releitura. Use o nível de isolamento padrão `READ COMMITTED`. O contrato pressupõe que as linhas sejam acrescentadas pelo framework. Uma futura rotina de desvinculação precisará coordenar exclusões com as gravações concorrentes.

## Testes de integração

O comando `cargo test --test account_databases` roda o contrato localmente em SQLite. Os testes externos usam as variáveis do provider. Cada execução cria novos usuários fictícios com emissores aleatórios em `.invalid`. As linhas permanecem no banco, de forma que o usuário de execução não precisa de `DELETE`. Use um esquema descartável com a migração já aplicada. Rode o comando correspondente ao seu banco.

```bash
ARARA_TEST_ACCOUNTS=1 cargo test --features postgres --test account_databases postgres_accounts -- --ignored
ARARA_TEST_ACCOUNTS=1 cargo test --features oracle --test account_databases oracle_accounts -- --ignored
```

A suíte cobre logins simultâneos, tentativa de vincular uma identidade a duas contas, conflito de duas identidades do mesmo emissor, repetição de vínculo, emissor com diferença de caixa, consulta de emissores e rejeição de conta inexistente.

## Referências

- [Isolamento de transações no PostgreSQL](https://www.postgresql.org/docs/current/transaction-iso.html)
- [Tipos RAW no Oracle Database 19c](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/Data-Types.html)
- [Tipos de parâmetros do driver Oracle para Rust](https://docs.rs/oracle/0.6.3/oracle/sql_type/trait.ToSql.html)
