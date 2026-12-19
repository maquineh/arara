# Multi-tenancy por schema

[English](../tenants.md) · **Português (Brasil)** · [Todos os guias](README.md)

A API gerada compartilha um pool e qualifica o nome das tabelas em cada consulta. Por exemplo, `GET /produtos/1` pode consultar `loja_a.produtos` ou `loja_b.produtos`. A configuração do servidor fornece o nome físico. O cabeçalho HTTP seleciona um identificador lógico, sujeito à autorização.

## Configurar dois tenants

1. Crie os schemas `loja_a` e `loja_b` e as permissões dos usuários do banco antes do primeiro `plan`. No Oracle, o schema corresponde ao usuário proprietário. Para PostgreSQL local, o [roteiro do Compose](docker.md) mostra o provisionamento. Use contas de implantação separadas em produção.
2. Configure o [Keycloak](keycloak.md). Para permitir leitura somente em `acme`, conceda os papéis de cliente `tenant:acme` e `produtos:read`. Para liberar os dois tenants, inclua também `tenant:bravo`. Use `produtos:write` e `produtos:delete` para autorizar as demais operações.
3. Com o banco e o emissor configurados, execute na raiz da aplicação gerada.

```sh
export ARARA_TENANTS=acme:loja_a,bravo:loja_b
unset ARARA_DEV_NO_AUTH
cargo run -- plan
```

Revise as tabelas qualificadas do plano. Depois, em um banco de teste, execute `cargo run -- migrate` e `cargo run -- serve`. A migração aditiva executa uma operação por recurso e schema. Não há transação única entre todos os schemas. Uma falha pode deixar operações anteriores aplicadas. Corrija a causa e confira o plano novamente. Não existe cópia automática de dados antigos de `public`.

Use um access token válido para a audiência da API.

```sh
printf 'Authorization: Bearer %s\nX-Tenant-ID: acme\n' "$ACCESS_TOKEN" |
  curl -i --header @- http://127.0.0.1:3000/produtos
```

| Situação | Resposta |
| --- | --- |
| Token inválido ou ausente | 401 |
| Token sem o papel da operação | 403 |
| Cabeçalho ausente, repetido ou malformado com tenants ativos | 400 |
| Identificador desconhecido ou sem permissão | 403 |
| Cabeçalho informado sem multi-tenancy configurado | 400 |

Os papéis de operação valem para **todos** os tenants aos quais a mesma identidade tem acesso. Para conceder escrita em um tenant e somente leitura em outro, adicione uma política por combinação de tenant e operação ou use tokens com escopos distintos. O CRUD não aplica regras de propriedade de registros.

Os identificadores têm até 63 bytes, começam com letra minúscula ASCII e admitem números e sublinhado. O nome lógico aceita também hífen. Os nomes `read`, `write` e `delete` são reservados para evitar colisões com os papéis de um recurso chamado `tenant`. O servidor rejeita nomes e schemas repetidos, nomes qualificados e schemas reservados. Não use palavras SQL reservadas. A variável ausente mantém o modo de schema padrão. Uma variável vazia é inválida. O modo de desenvolvimento sem autenticação não permite ativar tenants.

## Usar em handlers próprios

O filtro `Keycloak::require` coloca o `Principal` autenticado nas extensões. Registre `Tenants::from_env()?` e o pool com `App::service` e selecione o serviço no handler protegido.

```rust
use arara::{
    Inject, IntoResponse, axum::{Extension, http::HeaderMap, response::Response},
    crud::CrudService, keycloak::Principal, orm::Database, tenant::Tenants,
};

async fn escopo(
    headers: HeaderMap,
    Extension(user): Extension<Principal>,
    db: Inject<Database>,
    tenants: Inject<Tenants>,
) -> Response {
    let tenant = match tenants.resolve(&headers, Some(&user)) {
        Ok(value) => value,
        Err(error) => return error.into_response(),
    };
    let Ok(_service) = CrudService::new(&db, &tenant) else {
        return arara::axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    tenant.id().to_owned().into_response()
}
```

O [ORM](schema.md) não reescreve SQL bruto. Use a visão autorizada em todas as consultas e não confie em nomes de schema fornecidos por usuários, jobs ou parâmetros HTTP. Para isolamento com credenciais independentes, a aplicação precisa de pools separados. Ao reatribuir um schema, revise os papéis, os dados e o prefixo de cache.

## Cache, cota e eventos

O CRUD verifica os papéis antes de consultar a [cota compartilhada](rate-limit.md) e o [cache](redis.md). A invalidação afeta as páginas e itens do recurso naquele tenant. [Eventos](realtime.md) usam canais separados por tenant e recurso na instância da API. O ticket de acesso ao stream herda o escopo autorizado, dispensa o cabeçalho na conexão e expira em até 30 segundos. Em várias réplicas, mantenha afinidade entre emissão e uso do ticket. O [teste de integração](testes-api.md) executa o mesmo ID de produto em dois schemas e confere as leituras com o mesmo token nas duas réplicas.
