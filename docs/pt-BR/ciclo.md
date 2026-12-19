# Exclusão lógica e hooks

[English](../ciclo.md) · **Português (Brasil)** · [Todos os guias](README.md)

A exclusão lógica é opcional por modelo. Marque uma única coluna `Option<NaiveDateTime>` com `#[arara(soft_delete)]`. A macro verifica o tipo na compilação. O atributo de struct `hooks` ativa os callbacks de `Hooks`. Os dois recursos podem ser usados separadamente.

## Exemplo completo

O exemplo cria uma conta e, na mesma transação, exclui, consulta e restaura o registro. A operação sobre a estrutura da tabela deve ocorrer antes, por migration versionada ou por `db.auto_migrate::<Conta>().await?` em um esquema de desenvolvimento.

```rust
use arara_orm::{Database, Error, Hooks, Model, NaiveDateTime, Result};

#[derive(Model)]
#[arara(table = "contas", hooks)]
pub struct Conta {
    #[arara(generated)]
    id: i64,
    nome: String,
    #[arara(soft_delete)]
    removida_em: Option<NaiveDateTime>,
    #[arara(skip)]
    exibicao: String,
}

impl Hooks for Conta {
    fn before_save(&mut self) -> Result<()> {
        self.nome = self.nome.trim().to_owned();
        if self.nome.is_empty() {
            return Err(Error::Invalid("nome obrigatório"));
        }
        Ok(())
    }

    fn after_find(&mut self) -> Result<()> {
        self.exibicao = format!("{} · {}", self.id, self.nome);
        Ok(())
    }
}

pub async fn exemplo(db: &Database) -> Result<i64> {
    db.transaction(async |tx| {
        let conta = tx.model::<Conta>().create(&Conta {
            id: 0,
            nome: "   Ana ".into(),
            removida_em: None,
            exibicao: String::new(),
        }).await?;
        let id = conta.id;
        assert_eq!(conta.nome, "Ana");
        assert_eq!(tx.model::<Conta>().filter("id", id).delete().await?, 1);
        assert!(tx.model::<Conta>().get(id).await?.is_none());
        let removida = tx.model::<Conta>().only_deleted().get(id)
            .await?.ok_or(Error::NotFound)?;
        assert!(removida.removida_em.is_some());
        assert_eq!(tx.model::<Conta>().filter("id", id).restore().await?, 1);
        Ok(id)
    }).await
}
```

No pacote completo troque `arara_orm` por `arara::orm` e acrescente `crate_path = "arara::orm"` ao atributo de struct. No Arara Web, `App::new().orm(db)` fornece o mesmo `Database` por `Extension`.

## Visibilidade e gravação

| Operação | Efeito em um modelo com exclusão lógica |
| --- | --- |
| `find`, `first`, `get`, `count`, `project` e `pluck` | Selecionam apenas linhas sem data de exclusão |
| `with_deleted()` | Inclui ativas e excluídas na consulta atual |
| `only_deleted()` | Seleciona apenas linhas com data de exclusão |
| `delete()` | Preenche a data em UTC somente se estiver nula. Uma repetição afeta zero linhas |
| `restore()` | Limpa a data de linhas já excluídas que atendam aos filtros |
| `force_delete()` | Executa DELETE físico respeitando o escopo atual. Para expurgar uma linha já excluída use `only_deleted().filter("id", id).force_delete()` |
| `update`, `updates` e `save` | Respeitam o escopo de leitura. O escopo padrão protege linhas excluídas |
| `delete_sql()`, `restore_sql()` e `force_delete_sql()` | Mostram o SQL e os parâmetros sem executar callbacks |

`delete` permanece físico em modelos sem o atributo. `restore` e `only_deleted` exigem uma coluna de exclusão. A chamada `only_deleted().delete()` é rejeitada. Uma alteração em massa continua exigindo um filtro explícito ou `allow_all()`, inclusive com `only_deleted()`. O ORM recusa inserir linhas já marcadas e bloqueia a edição direta do marcador com `update`. `save` ignora essa coluna.

A data usa o relógio do banco, com [statement_timestamp e AT TIME ZONE no PostgreSQL](https://www.postgresql.org/docs/current/functions-datetime.html) ou [SYS_EXTRACT_UTC no Oracle](https://docs.oracle.com/en/database/oracle/oracle-database/19/sqlrf/SYS_EXTRACT_UTC.html). O valor persistido é um TIMESTAMP sem fuso em UTC. As linhas continuam ocupando chaves únicas e mantendo referências. Se precisar reutilizar um identificador de negócio, defina a regra de unicidade no esquema. Uma exclusão lógica não apaga dados pessoais nem aciona cascatas de DELETE.

O escopo aplicado à origem não altera o escopo dos descendentes em [preloads](preload.md). Um registro pai excluído pode ser consultado com `with_deleted`, mas os filhos e os vínculos continuam visíveis apenas quando ativos. A restauração do pai não restaura os filhos.

## Ordem dos hooks

Todos os métodos retornam `Result<()>` e têm implementação vazia por padrão. Os callbacks recebem modelos ou informações da operação e executam de forma síncrona.

| Operação | Ordem |
| --- | --- |
| `create` | `before_save(&mut self)` → `before_create(&mut self)` → INSERT → `after_create(&self)` com ID → `after_save(&self)` |
| `save` | `before_save(&mut self)` → `before_update(changes)` → UPDATE → `after_update(n)` → `after_save(&self)` se a linha foi atualizada |
| `update` e `updates` | `before_update(changes)` → UPDATE → `after_update(n)` |
| `delete` e `force_delete` | `before_delete(permanent)` → instrução → `after_delete(permanent, n)` |
| `restore` | `before_restore()` → UPDATE → `after_restore(n)` |
| Leitura de modelos | Decodificação → `after_find(&mut self)` → preload das relações |

`changes` tem tipo `&[(&str, Value)]`, `n` é o total de linhas afetadas em `u64` e `permanent` é um `bool` que indica remoção física. Os callbacks de alterações parciais e exclusão são funções associadas por comando, inclusive se a contagem for zero. Não carregam cada linha do banco. Para validar alterações parciais implemente `before_update` além de `before_save`. Projeções e SQL manual não disparam hooks.

Para `create` e `save` o ORM trabalha sobre uma cópia reconstruída dos campos persistidos. Campos `skip` começam com `Default` e a referência original do chamador permanece intacta. O hook de `save` não pode redirecionar a escrita para outra chave nem trocar o marcador de exclusão. Reserve `after_find` para campos de apresentação e preserve as chaves usadas nos relacionamentos.

## Erros e transações

Uma escrita com hooks usa uma transação própria ou participa da transação de `tx.model`. Os callbacks posteriores ao SQL ainda ocorrem **antes do commit**. Uma falha desfaz a escrita. Em uma transação do chamador, a falha marca a transação para rollback e `commit()` devolve `Error::RollbackOnly` mesmo se o erro do callback for capturado. Propague os erros com `?`. Ao executar [lotes](lotes.md), a regra abrange todos os grupos da chamada.

Evite rede, e-mails ou efeitos externos nesses callbacks. O rollback do banco não cancela efeitos externos. Para processamento assíncrono, grave um evento em uma tabela da mesma transação e publique após a confirmação. Confira o [contrato executável](../../crates/arara-orm/tests/lifecycle.rs).
