# Persistência em cascata

[English](../cascata.md) · **Português (Brasil)** · [Todos os guias](README.md)

Use `arara_orm::cascade::Cascade` para gravar um pai e seus dependentes na mesma transação. No Arara Web o caminho é `arara::orm::cascade::Cascade`. A operação só percorre os ramos declarados. Uma coleção omitida ou vazia preserva todas as linhas existentes.

## Criar uma pessoa com perfil, telefones e grupos

O modelo `Pessoa` recebe o ID do banco. O ORM preenche a coluna `pessoa_id` de cada dependente em memória antes da gravação. Os grupos já existem. A função de ligação cria um registro novo para cada grupo, com as duas chaves e o papel inicial da pessoa.

```rust
use arara_orm::{Database, Model, Result, cascade::Cascade};

#[derive(Model)]
#[arara(table = "pessoas")]
struct Pessoa {
    #[arara(generated)]
    id: i64,
    nome: String,
}

#[derive(Model)]
#[arara(table = "perfis")]
struct Perfil {
    #[arara(generated)]
    id: i64,
    pessoa_id: i64,
    cargo: String,
}

#[derive(Model)]
#[arara(table = "telefones")]
struct Telefone {
    #[arara(generated)]
    id: i64,
    pessoa_id: i64,
    numero: String,
}

#[derive(Model)]
#[arara(table = "grupos")]
struct Grupo {
    id: i64,
    nome: String,
}

#[derive(Model)]
#[arara(table = "participacoes")]
struct Participacao {
    #[arara(generated)]
    id: i64,
    pessoa_id: i64,
    grupo_id: i64,
    papel: String,
}

async fn cadastrar(db: &Database, grupos: &[Grupo]) -> Result<i64> {
    let pessoa = Pessoa { id: 0, nome: "Ana".into() };
    let perfil = Perfil { id: 0, pessoa_id: 0, cargo: "Analista".into() };
    let telefones = [
        Telefone { id: 0, pessoa_id: 0, numero: "1001".into() },
        Telefone { id: 0, pessoa_id: 0, numero: "1002".into() },
    ];

    let criada = Cascade::new(db, &pessoa)
        .has_one(Perfil::COL_PESSOA_ID, &perfil)
        .has_many(Telefone::COL_PESSOA_ID, &telefones)
        .many_to_many(
            Participacao::COL_PESSOA_ID,
            Participacao::COL_GRUPO_ID,
            grupos,
            |p, g| Participacao {
                id: 0,
                pessoa_id: p.id,
                grupo_id: g.id,
                papel: "leitor".into(),
            },
        )
        .create().await?;
    Ok(criada.id)
}

async fn atualizar(db: &Database, pessoa: &Pessoa, telefone: &Telefone) -> Result<()> {
    Cascade::new(db, pessoa)
        .has_many(Telefone::COL_PESSOA_ID, std::slice::from_ref(telefone))
        .save().await
}
```

Crie as tabelas antes de executar o exemplo. Defina as FKs para `pessoas.id` e `grupos.id` nas [migrations](migrations.md). Use `UNIQUE (pessoa_id)` em `perfis` para garantir a cardinalidade 1:1 e `UNIQUE (pessoa_id, grupo_id)` em `participacoes`. O [AutoMigrate](automigrate.md) não infere essas restrições.

## Comportamento

| Etapa | `create()` | `save()` |
| --- | --- | --- |
| Pai | Insere e devolve o modelo com a chave | Atualiza pela chave. Retorna `Ok(())` em caso de sucesso |
| `has_one`, `has_many` | Insere os filhos com a chave do pai | Atualiza filhos existentes pela chave de cada um e pela FK do pai |
| `many_to_many` | Cria vínculos com destinos existentes | Acrescenta apenas os vínculos novos enviados |
| Coleção ausente ou vazia | Não grava filhos nesse ramo | Preserva registros e vínculos anteriores |

- Use chaves compatíveis dos dois lados da relação. As FKs devem ser diferentes da chave primária do filho ou da tabela de ligação. Chaves compostas e PK compartilhada ficam fora desta versão.
- Em `save`, o pai e os filhos precisam estar ativos. Se um filho pertence a outra pessoa, a atualização afeta zero linhas, a operação devolve `Error::NotFound` e a transação é desfeita. Os campos editáveis são gravados como no `save` comum.
- A função de ligação recebe o pai com a chave definitiva e o destino informado. Seus campos de chave são conferidos antes da inclusão. Em `save`, envie somente as participações novas. A tentativa de recriar um par protegido por UNIQUE falha e reverte a operação. Destinos repetidos na mesma lista são recusados.
- Os destinos N:N são conferidos no banco em lotes de até 900 chaves com `FOR UPDATE`, respeitando a exclusão lógica. Mantenha a transação curta. A função de ligação recebe os dados do chamador. Faça as verificações de autorização e de regras de negócio antes de gravar.
- A operação usa os [hooks](ciclo.md) de cada modelo. Os filhos e os vínculos usam inserção em [lotes](lotes.md). A entrada permanece intacta. Para recuperar os IDs dos filhos, use uma consulta com [preload](preload.md).
- Os ramos ligam os dependentes diretamente ao pai. Para operações em níveis adicionais, componha chamadas dentro de `db.transaction(async |tx| { ... })` e use `Cascade::new(tx, &pai)`. Propague falhas com `?`. Uma falha invalida a unidade de trabalho em andamento. Não há remoção automática em cascata.

## Verificação

O [teste de integração](../../crates/arara-orm/tests/cascade.rs) cria cinco tabelas de teste com restrições de integridade. Use apenas um esquema descartável, vazio e com permissão para DDL. Configure o [driver](bancos.md) e escolha o comando de integração correspondente ao banco.

```sh
cargo test --locked -p arara-orm --all-features --test cascade
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --test cascade -- --ignored postgres
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --test cascade -- --ignored oracle
```
