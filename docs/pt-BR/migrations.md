# Migrations do Arara ORM

[English](../migrations.md) · **Português (Brasil)** · [Todos os guias](README.md)

O migrador executa versões explícitas, ordenadas por um inteiro positivo. Cada versão tem um nome, comandos de instalação (`up`) e comandos de reversão (`down`). O programa escolhe o SQL do dialeto. Nenhum comando é inferido de mudanças no modelo Rust.

Para sincronizar campos opcionais ou criar tabelas a partir de modelos Rust, consulte o [AutoMigrate](automigrate.md). A CLI trabalha com os scripts de versões e os checksums do histórico. O AutoMigrate compara os modelos com o catálogo atual do banco.

## Executar a CLI independente

O binário `arara-migrate` faz parte de `arara-orm`. Use-o sem iniciar o servidor web. Configure as [variáveis de conexão](bancos.md) com uma conta de migração e execute os comandos na raiz do projeto. Para experimentar, use um banco descartável. O exemplo cria a tabela `livros` e o índice `ix_livros_autor`.

```sh
cargo run --locked -p arara-orm --bin arara-migrate -- postgres ./migrations status
cargo run --locked -p arara-orm --bin arara-migrate -- postgres ./migrations up
cargo run --locked -p arara-orm --bin arara-migrate -- postgres ./migrations status
```

Após instalar as duas versões, o comando abaixo desfaz apenas o índice. Uma segunda reversão removeria a tabela e seus dados. Verifique o estado antes de reverter.

```sh
cargo run --locked -p arara-orm --bin arara-migrate -- postgres ./migrations down 1
```

Para usar Oracle, instale o Oracle Client, configure o serviço e habilite a feature correspondente. O comando de inspeção pode criar a tabela de histórico na primeira execução.

```sh
cargo run --locked -p arara-orm --no-default-features --features oracle --bin arara-migrate -- oracle ./migrations status
cargo run --locked -p arara-orm --no-default-features --features oracle --bin arara-migrate -- oracle ./migrations up
```

Também é possível compilar um binário para os dois drivers com `cargo build --locked -p arara-orm --all-features --release --bin arara-migrate`. Consulte `arara-migrate --help`. A opção `down` exige uma quantidade explícita de passos. Use `ARARA_MIGRATIONS_TABLE` se precisar de um nome de histórico próprio. Uma execução inválida ou uma falha de banco devolve código de saída diferente de zero. O comando `status` imprime uma tabela com versão, estado, nome e checksum, inclusive quando detecta uma operação pendente de reconciliação.

### Organização dos scripts

Passe o diretório pai dos dialetos à CLI. Ela acrescenta `postgres` ou `oracle`, conforme a opção escolhida. A tabela mostra arquivos incluídos no projeto.

| Caminho relativo | Função |
| --- | --- |
| `migrations/postgres/001_livros/up/001.sql` | Cria a tabela PostgreSQL com chave de identidade |
| `migrations/oracle/001_livros/up/001.sql` | Cria a tabela Oracle com chave de identidade |
| `migrations/postgres/002_indice_autor/up/001.sql` | Instala o índice de autor |
| `migrations/postgres/002_indice_autor/down/001.sql` | Remove o índice durante a reversão |

Cada pasta de versão tem o formato `NNN_nome`, com nome composto por letras ASCII, números, sublinhados e hífens. Ela deve conter exatamente os subdiretórios `up` e `down`, ambos preenchidos. Cada arquivo é um único comando UTF-8 em `001.sql`, `002.sql` e assim por diante. O carregador recusa entradas extras, versões repetidas, links simbólicos dentro do plano e numeração inconsistente. Use números positivos com pelo menos três dígitos e largura uniforme por diretório. São permitidos saltos de versão.

Os arquivos de cada direção rodam em ordem **crescente**. Se uma versão cria duas tabelas dependentes, seu primeiro arquivo de `down` deve remover a tabela dependente. O migrador inverte a ordem das versões ao reverter, preservando a ordem dos arquivos dentro de cada diretório. Use o mesmo diretório confiável e as mesmas quebras de linha em todas as instalações de um ambiente.

## Definir e instalar pela API Rust

O exemplo usa o pacote `arara-orm` diretamente. Quando a aplicação importa o módulo integrado, substitua `arara_orm` por `arara::orm`.

```rust
use arara_orm::{
    Database, Dialect, Executor, Result,
    migration::{Migration, Migrator, State},
};

pub async fn instalar(db: &Database) -> Result<Vec<i64>> {
    let criar: &[&str] = match db.dialect() {
        Dialect::Postgres => &[
            "CREATE TABLE produtos (id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, nome VARCHAR(120) NOT NULL)",
        ],
        Dialect::Oracle => &[
            "CREATE TABLE produtos (id NUMBER(19) GENERATED ALWAYS AS IDENTITY PRIMARY KEY, nome VARCHAR2(120 CHAR) NOT NULL)",
        ],
    };
    let plano = [
        Migration::new(10, "produtos", criar, &["DROP TABLE produtos"]),
        Migration::new(
            20, "indice_nome",
            &["CREATE INDEX ix_produto_nome ON produtos (nome)"],
            &["DROP INDEX ix_produto_nome"],
        ),
    ];
    let m = Migrator::new(&plano)?.with_history("loja_migrations")?;
    for v in m.status(db).await? {
        if v.state == State::Pending {
            println!("Pendente {} {}", v.version, v.name);
        }
    }
    m.up(db).await
}
```

- `status(db)` cria a tabela de histórico se precisar e verifica o plano. Exige uma conexão com privilégios de migração. Não instala as tabelas de negócio.
- `up(db)` aplica todas as versões pendentes, em ordem, e devolve os números executados. Uma nova chamada sem alterações devolve uma lista vazia.
- `down(db, 1)` reverte só o índice do exemplo. `down(db, 2)`, se ambas as versões estiverem aplicadas, reverte o índice e em seguida remove a tabela **e seus dados**. Zero passos ou uma quantidade superior à instalada produzem erro antes de iniciar os scripts.

A tabela padrão é `arara_schema_migrations`. O método opcional `with_history` separa planos de aplicações diferentes no mesmo esquema. Escolha um nome SQL simples de até 30 bytes, começando com letra ASCII e contendo apenas letras ASCII, números e sublinhado. Use o mesmo nome em todas as execuções do plano.

Cada posição de `up` ou `down` representa **um comando completo**. Você pode usar `include_str!("001_create.sql")` para carregar o comando em tempo de compilação. O executor preserva ponto e vírgula dentro de textos e blocos. Para SQL simples no Oracle, omita o terminador do SQL*Plus. Para PL/SQL, use o bloco completo terminado por `END;`, sem a linha com barra.

Aceite somente scripts de origem confiável revisados pela equipe. Deixe o controle da transação com o migrador. Existe uma verificação básica de comandos de transação no início do texto, sem análise completa do SQL. Use uma credencial de migração no processo de implantação, separada da credencial da aplicação, e selecione um esquema controlado. Revise backup e impacto nos dados antes de executar um `down`.

## Controle de divergência e concorrência

O histórico mantém a versão, o nome, o checksum SHA-256, a fase e a data da última alteração. O checksum inclui versão, nome, ordem e conteúdo exato dos comandos nas duas direções, inclusive quebras de linha. Padronize os arquivos SQL em UTF-8 com LF. O histórico instalado deve corresponder a um prefixo do plano, sem mudanças retroativas, versões desconhecidas ou lacunas. Para modificar uma versão já instalada, acrescente uma nova versão. Desfazer uma versão remove sua linha do histórico ativo. Guarde as evidências de implantação separadamente se precisar de auditoria histórica.

**PostgreSQL.** Um advisory lock transacional de chave fixa serializa os migradores do Arara no mesmo banco, incluindo a primeira criação do histórico. O lote inteiro de uma chamada roda em uma transação. Uma falha desfaz os comandos transacionais e as atualizações do histórico. Use o isolamento padrão `READ COMMITTED`. Operações que exigem execução fora de transação, como `CREATE INDEX CONCURRENTLY`, precisam de um processo separado.

**Oracle.** O DDL pode confirmar alterações implicitamente. O migrador bloqueia a tabela de histórico por até cinco segundos de espera, confere o plano, grava `dirty_up` ou `dirty_down` e confirma essa reserva antes do script. Durante a execução, outra tentativa de alterar o esquema encontra a reserva e falha. Ao terminar, o migrador confirma `applied` ou remove a linha revertida. Entre versões, ele confere novamente o histórico sob bloqueio. Uma falha pode deixar versões anteriores confirmadas e uma versão parcial. Planeje uma única execução de implantação por vez.

| Estado | Interpretação | Ação |
| --- | --- | --- |
| `Pending` | Versão sem registro no histórico | Aplicar com `up` |
| `Applied` | Versão instalada e checksum conferido | Manter ou reverter em ordem inversa |
| `DirtyUp` | Instalação em andamento ou interrompida | Conferir a execução e o esquema |
| `DirtyDown` | Reversão em andamento ou interrompida | Conferir a execução e o esquema |

## Recuperação de interrupção no Oracle

1. Verifique se outra execução ainda está ativa. Só inicie a recuperação com os demais migradores parados.
2. Confira `status(db)`, o histórico, os logs da implantação e o estado real dos objetos e dados de cada comando. Preserve uma cópia do histórico e do banco antes de intervir.
3. Com o responsável pelo banco, conclua os comandos faltantes ou restaure o estado anterior. Se a versão estiver integralmente instalada, a fase esperada é `applied`. Se estiver integralmente revertida, o registro deve estar ausente. Corrija apenas a versão reconciliada, em operação controlada e auditada que confira versão, checksum e fase original.
4. Verifique o plano novamente, teste o esquema e só então retome as implantações. A biblioteca não elimina reservas expiradas automaticamente, pois o tempo decorrido não indica quais comandos foram confirmados.

## Testes

Os comandos de integração usam as variáveis do [driver escolhido](bancos.md), exigem permissão de DDL e criam objetos temporários de teste com nomes exclusivos. Execute em um banco descartável. Uma interrupção pode deixar tabelas com prefixo `mig_h_` ou `mig_t_`.

```sh
cargo test --locked -p arara-orm --bin arara-migrate
cargo test --locked -p arara-orm --lib migration::
cargo test --locked -p arara-orm --test migrations
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --features postgres --test migrations -- --ignored postgres_migrations
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --test migrations -- --ignored oracle_migrations
```

O contrato inclui instalação, idempotência, detecção de alteração em `down`, reversão, reaplicação e falha proposital de DDL. O teste do PostgreSQL também executa duas instalações concorrentes. O teste Oracle confere a reserva persistente após erro e o bloqueio de novas tentativas.

## Referências

- [PostgreSQL, bloqueios consultivos](https://www.postgresql.org/docs/current/explicit-locking.html#ADVISORY-LOCKS)
- [Oracle 19c, COMMIT e DDL](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/COMMIT.html)
- [Oracle 19c, LOCK TABLE](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/LOCK-TABLE.html)
