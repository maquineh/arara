# Auditoria de acessos e de alterações

[English](../audit.md) · **Português (Brasil)** · [Todos os guias](README.md)

O Arara 1.0 correlaciona cada resposta HTTP com as alterações confirmadas pelo CRUD. O campo `request_id` corresponde ao `X-Request-ID` criado pelo servidor. Use esse valor ao investigar uma resposta, inclusive se a conexão terminou antes de o cliente recebê-la.

## Ativação na API gerada

A feature `platform` inclui `audit`. A auditoria fica desligada até a aplicação receber `ARARA_AUDIT=1`. Mantenha a configuração em todas as réplicas e nos comandos de migração. Prepare o banco e os [tenants](cli.md) da aplicação antes de executar o plano.

```sh
export ARARA_AUDIT=1
cargo run -- plan
cargo run -- migrate
```

Cada schema configurado recebe uma tabela `arara_audit`. No modo simples, o Arara usa o schema padrão da conexão e o tenant `default`. Confira o DDL em `plan` antes de aplicar `migrate` em uma janela de implantação. O servidor verifica se a migração está em dia sem executar DDL.

Configure `ARARA_AUDIT_KEY` por meio do [Vault](vault.md) ou do gerenciador de segredos do ambiente. O comando `serve` exige uma chave de pelo menos 32 bytes quando a auditoria está ativa. Use uma chave aleatória exclusiva dessa finalidade e compartilhe-a entre as réplicas do mesmo ambiente. Em um teste local, gere uma chave temporária no shell.

```sh
export ARARA_AUDIT_KEY="$(openssl rand -hex 32)"
cargo run -- serve
```

## Como ler o log HTTP

Cada resposta gera uma linha JSON no `stderr` com `event` igual a `arara.http.access`. Os demais diagnósticos do serviço podem aparecer na mesma saída. Filtre pelo campo `event` no coletor. A tabela mostra os campos principais.

| Campo | Significado |
| --- | --- |
| `request_id` | ID aleatório gerado pelo servidor, mesmo se o cliente enviar um ID próprio |
| `created_ms` e `elapsed_ms` | Horário Unix em milissegundos e tempo até a resposta |
| `method` e `route` | Método HTTP conhecido e modelo cadastrado, como `/pedidos/{id}`. Métodos desconhecidos aparecem como `OTHER` e rotas ausentes como `<fallback>` |
| `action` | `read`, `write`, `delete`, `options` ou `other`, conforme o método |
| `status` e `outcome` | Código HTTP e classificação `success`, `denied` para 401/403, `limited` para 429, `rejected` para outros 4xx ou `error` para 5xx |
| `tenant_id` e `actor_id` | Tenant autorizado e pseudônimo do ator. Ambos ficam nulos se a requisição terminar antes da autorização ou se a rota não associar uma identidade |

Nos controllers gerados o pseudônimo usa HMAC-SHA-256 sobre o tenant e o principal validado, que reúne emissor e sujeito do Keycloak. A mesma pessoa tem identificadores diferentes em tenants distintos. Uma troca de chave também muda os identificadores futuros. O modo de desenvolvimento sem autenticação representa todos os acessos locais com o mesmo pseudônimo.

A auditoria omite URL bruta, parâmetros de rota, query string, cabeçalhos de autorização, tickets, cookies, IP e corpos de requisição e resposta. Escolha nomes técnicos para tenants e rotas estáticas. O acesso a SSE e WebSocket corresponde à abertura da conexão. Em GraphQL, o status representa a resposta HTTP geral, inclusive quando um erro de campo vem dentro de uma resposta 200.

## Trilha transacional

As operações `created`, `updated` e `deleted` dos recursos gerados inserem uma linha na mesma transação da alteração. Se a [outbox](outbox.md) estiver habilitada, o evento participa dessa transação. Uma falha ao escrever a trilha desfaz a alteração e o evento. Consultas, negações, DTOs inválidos e escritas que não encontram o registro produzem apenas o log HTTP. Uma falha posterior ao commit, por exemplo durante o envio da resposta, pode gerar um status HTTP de erro mesmo que a linha esteja confirmada.

Para investigar uma requisição, consulte no schema autorizado o ID devolvido pelo servidor. Em PostgreSQL use `$1` como parâmetro. No Oracle use `:1`.

```sql
SELECT id, request_id, created_ms, tenant_id, actor_id, http_method,
       action_name, resource_name, record_id, outcome
FROM arara_audit
WHERE request_id = $1
ORDER BY created_ms, id;
```

O campo `id` identifica cada alteração, `record_id` é a chave numérica do objeto, `resource_name` identifica a coleção e `outcome` vale `committed` para as linhas visíveis após a confirmação. A saída HTTP depende do coletor e não participa da transação SQL. A tabela é uma tabela comum do ORM. Separe as permissões de migração, inserção e consulta, limite o acesso e defina a retenção de registros e backups. A aplicação não remove registros automaticamente nem impede que administradores do banco alterem a tabela.

## Uso em código próprio

Com a feature `audit`, instale a camada antes de chamar `into_router` ou `run`. O exemplo usa um banco do tipo `arara::orm::Database` cujo schema já passou pela migração.

```rust
use arara::{App, audit::{Audit, AuditLog}};

let log = AuditLog::new(db.clone(), "acme", Some("loja_a"))?;
let audit = Audit::from_env(vec![log])?;
let app = audit.install(App::new());
```

Para acessos HTTP sem persistência, use `Audit::http(chave.as_bytes())?`. O método `with_sink` recebe uma função síncrona que substitui a saída padrão. Evite bloquear a requisição ao enviar os registros a um coletor.

Rotas próprias recebem `Inject<AuditRequest>`. Depois da autorização, associe o tenant e o principal validados uma única vez e registre cada escrita com o mesmo `tx` usado pela operação. Passe somente nomes de coleção estáticos e IDs técnicos. O exemplo pressupõe que o servidor verificou o acesso a `acme` e resolveu o schema `loja_a`.

```rust
audit_request.identify("acme", Some("loja_a"), &principal_verificado)?;
db.schema("loja_a")?.transaction(async |tx| {
    let salvo = tx.model::<Pedido>().create(&pedido).await?;
    audit_request.record(tx, "created", "pedidos", salvo.id).await
}).await?;
```

O método `record` valida o schema e o dialeto e marca a transação como inválida se houver erro. Use o mesmo banco para a configuração e para o trabalho de negócio. Operações diretas do ORM e serviços criados manualmente com `CrudService::new` exigem registro explícito.

## Verificação

O primeiro teste verifica a omissão de dados sensíveis, status HTTP e correlação. O segundo usa um PostgreSQL descartável com permissão para criar schemas, conexão configurada em `ARARA_POSTGRES_URL` e, se necessário, `ARARA_POSTGRES_CA`. Ele usa um emissor local, dois tenants e uma restrição SQL intencional para confirmar o rollback da exclusão.

```sh
cargo test --locked -p arara --no-default-features --features audit --test audit
cargo test --locked -p arara --no-default-features --features audit,crud,postgres --test audit_postgres -- --ignored
```

Para executar o contrato de auditoria no Oracle, use o [Oracle Client](oracle-orm.md) e um schema descartável com quota e DDL. Configure `ARARA_ORACLE_USER`, `ARARA_ORACLE_PASSWORD` e `ARARA_ORACLE_DSN`. O teste exige que `arara_audit` e `arara_audit_orders` ainda não existam. Ele cria as duas tabelas, verifica a correlação, força uma falha de auditoria e confere o rollback antes de remover as tabelas.

```sh
ARARA_ORM_TEST=1 cargo test --locked -p arara --no-default-features --features audit,oracle --test audit_oracle oracle_ -- --ignored
```
