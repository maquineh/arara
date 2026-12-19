# Cascading writes

**English** · [Português (Brasil)](pt-BR/cascata.md) · [All guides](README.md)

Use `arara_orm::cascade::Cascade` to write a parent and its dependents in one transaction. In Arara Web, use `arara::orm::cascade::Cascade`. The operation follows only the branches you declare. Omitting a collection or passing an empty one preserves all existing rows.

## Create a person with a profile, phone numbers, and groups

The database generates the ID for `Pessoa`. Before writing each dependent, the ORM sets its `pessoa_id` field in memory. The groups already exist. The function that builds the association creates a new row for each group with both keys and the person's initial role.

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

Create the tables before running this example. Define the foreign keys referencing `pessoas.id` and `grupos.id` in your [migrations](migrations.md). Add `UNIQUE (pessoa_id)` to `perfis` to enforce a one-to-one relationship and `UNIQUE (pessoa_id, grupo_id)` to `participacoes`. [AutoMigrate](automigrate.md) does not infer these constraints.

## Behavior

| Step | `create()` | `save()` |
| --- | --- | --- |
| Parent | Inserts the parent and returns the model with its key | Updates by key. Returns `Ok(())` on success |
| `has_one`, `has_many` | Inserts children with the parent's key | Updates existing children using each child's key and its foreign key to the parent |
| `many_to_many` | Creates links to existing targets | Adds only the new links you supply |
| Missing or empty collection | Writes no children for that branch | Preserves previous records and links |

- Use compatible keys on both sides of the relationship. Foreign keys must differ from the primary key of the child or join table. This version does not support composite or shared primary keys.
- For `save`, both the parent and the children must be active. If a child belongs to another person, the update affects zero rows, the operation returns `Error::NotFound`, and the transaction rolls back. Editable fields follow the usual `save` behavior.
- The function that builds the association receives the parent with its final key and the supplied target. The ORM checks the link's key fields before inserting it. For `save`, supply only new memberships. Recreating a pair protected by UNIQUE fails and rolls back the operation. The ORM also rejects duplicate targets in the same list.
- The ORM checks many-to-many targets in the database in batches of up to 900 keys using `FOR UPDATE`. These checks respect soft deletes. Keep the transaction short. The function that builds the link receives caller-supplied data. Check permissions and business rules before writing.
- Each model's [hooks](ciclo.md) run during the operation. The ORM inserts children and links in [batches](lotes.md) and leaves the input unchanged. To retrieve child IDs, run a query with [preloading](preload.md).
- Each branch connects dependents directly to the parent. For deeper relationships, combine calls inside `db.transaction(async |tx| { ... })` and use `Cascade::new(tx, &pai)`. Propagate errors with `?`. A failure invalidates the current unit of work. The ORM does not cascade deletes automatically.

## Verification

The [integration test](../crates/arara-orm/tests/cascade.rs) creates five test tables with integrity constraints. Use an empty, disposable schema with DDL permissions. Configure the [driver](bancos.md) and run the integration command for your database.

```sh
cargo test --locked -p arara-orm --all-features --test cascade
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --test cascade -- --ignored postgres
ARARA_ORM_TEST=1 cargo test --locked -p arara-orm --no-default-features --features oracle --test cascade -- --ignored oracle
```
