# Telemetria de operações SQL

[English](../telemetria.md) · **Português (Brasil)** · [Todos os guias](README.md)

A telemetria é opcional. Habilite `telemetry` na biblioteca independente ou `orm-telemetry` no Arara Web, junto com `postgres` ou `oracle`. O ORM cria os instrumentos no primeiro uso e os reaproveita. **Instale o provedor global de métricas antes da primeira consulta**, inclusive antes do AutoMigrate. Se esse passo for omitido, os eventos de `tracing` continuam disponíveis, mas os instrumentos podem ficar ligados a um provedor sem exportação durante toda a execução.

## O que se mede

Cada comando SQL enviado pelo executor do ORM registra a duração e, conforme o resultado, um contador de linhas ou de falhas. Uma gravação em lote com três instruções produz três medições. O tempo é o observado pelo cliente durante a chamada SQL. Os comandos internos de controle dos savepoints, a abertura e o encerramento da transação e os callbacks da aplicação não são cronometrados como etapas independentes.

| Instrumento no escopo `arara-orm` | Tipo | Interpretação |
| --- | --- | --- |
| `db.client.operation.duration` | Histograma em segundos | Duração de cada operação. A contagem do histograma inclui sucessos e falhas |
| `arara.orm.operation.errors` | Contador de falhas | Incrementa uma vez por comando com erro ou espera cancelada |
| `arara.orm.operation.rows` | Contador de linhas | Soma as linhas retornadas pela consulta ou afetadas pela escrita |

O atributo `db.system.name` vale `postgresql` ou `oracle.db`. O atributo `db.operation.name` representa a primeira palavra reconhecida, por exemplo `SELECT`, `INSERT` ou `UPDATE`. Um comando desconhecido ou iniciado por comentário recebe `OTHER`. O atributo `error.type` só acompanha falhas. O ORM classifica erros em categorias fixas, como `pool_timeout`, `database` e `decode`. O valor `cancelled` indica que o futuro foi descartado durante a espera. Isso não confirma o estado da transação no servidor. Uma exclusão lógica aparece como `UPDATE`. Um `SELECT COUNT(*)` bem-sucedido retorna uma linha, independentemente do número contido nela.

## Configuração local

Na aplicação consumidora, habilite a feature no Cargo.toml e use a mesma série de versão da API OpenTelemetry no SDK e no exportador. O exemplo usa saída de terminal para desenvolvimento com os pacotes extraídos ao lado da aplicação.

```toml
[dependencies]
arara-orm = { path = "../arara-orm-v0.4.0/crates/arara-orm", features = ["telemetry", "postgres"] }
opentelemetry = { version = "0.31", default-features = false, features = ["metrics"] }
opentelemetry_sdk = { version = "0.31", default-features = false, features = ["metrics"] }
opentelemetry-stdout = { version = "0.31", default-features = false, features = ["metrics"] }
tracing-subscriber = { version = "0.3", features = ["env-filter"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

A configuração abaixo faz uma consulta de leitura no PostgreSQL usando as [variáveis do banco](bancos.md) e encerra o provedor explicitamente para concluir a exportação. Execute-a num processo novo. Se já houver um subscriber de logs, acrescente o filtro do ORM à configuração existente e preserve a configuração das demais bibliotecas.

```rust
use arara_orm::{Database, Executor, Kind, Statement, db::Postgres};
use opentelemetry_sdk::metrics::SdkMeterProvider;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter("off,arara_orm::sql=debug")
        .init();

    let provider = SdkMeterProvider::builder()
        .with_periodic_exporter(opentelemetry_stdout::MetricExporter::default())
        .build();
    opentelemetry::global::set_meter_provider(provider.clone());

    let db = Database::from_postgres(Postgres::from_env().await?);
    let stmt = Statement::new("SELECT 1::bigint".to_owned(), vec![], vec![Kind::I64]);
    let result = db.run(stmt).await;

    tokio::task::spawn_blocking(move || provider.shutdown()).await??;
    result?;
    Ok(())
}
```

Para usar o Oracle, desative as features padrão do ORM, escolha `features = ["telemetry", "oracle"]` e troque o driver por `Database::from_oracle(arara_orm::db::Oracle::from_env().await?)`. Uma consulta de leitura equivalente é `SELECT CAST(1 AS NUMBER(19)) FROM DUAL`. Para produção, configure um exportador compatível com seu coletor no processo da aplicação. O ORM não configura URL, autenticação, SDK ou política de envio.

## Logs e correlação

O alvo de `tracing` é `arara_orm::sql`. O span `db.client.operation` herda o contexto de tracing da tarefa atual. Os eventos de sucesso usam DEBUG com `duration_ms`, `failed=false` e `affected`. Falhas usam WARN com `failed=true` e `error.type`. A exportação de spans para um coletor exige que a aplicação instale uma camada de tracing compatível. O provedor de métricas atua separadamente.

O módulo registra a categoria do comando sem publicar SQL bruto, parâmetros, nomes de tabelas, schemas, identificadores de clientes ou o texto de erros. Esse limite se aplica ao módulo do ORM. A aplicação e os drivers têm seus próprios logs. Não registre `Statement`, DSNs ou valores vinculados em logs compartilhados. Evite incluir dados do usuário nos spans que envolvem a consulta.

## Verificação

Os testes locais usam a API de instrumentos do OpenTelemetry com um coletor em memória e um subscriber de teste. Os testes de integração fazem duas leituras, dentro e fora de transação, e conferem que há um evento por comando sem o nome de coluna de teste. Selecione um banco de desenvolvimento configurado.

```sh
cargo test --locked -p arara-orm --all-features --lib telemetry
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --all-features --lib -- --ignored postgres_telemetry
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --all-features --lib -- --ignored oracle_telemetry
```

Consulte as [convenções de métricas de banco de dados](https://opentelemetry.io/docs/specs/semconv/db/database-metrics/), o [construtor do provedor Rust](https://docs.rs/opentelemetry_sdk/0.31.0/opentelemetry_sdk/metrics/struct.MeterProviderBuilder.html) e o [exportador de terminal](https://docs.rs/opentelemetry-stdout/0.31.0/opentelemetry_stdout/struct.MetricExporter.html).
