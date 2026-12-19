# RBAC com Keycloak

[English](../keycloak.md) · **Português (Brasil)** · [Todos os guias](README.md)

A feature `keycloak` permite que a API valide access tokens JWT do Keycloak sem consultar o servidor a cada pedido. Ela funciona sozinha e também vem habilitada em `crud`. O login OIDC com sessão em cookie continua disponível pela feature `auth`. Uma sessão do navegador, por si só, não autoriza uma requisição Bearer.

## Configurar uma API

1. Crie ou selecione o client OIDC da API no realm. Neste exemplo o client é `loja` e o realm é `comercio`.
2. No client da API, crie papéis para cada operação. Atribua-os ao usuário, grupo ou conta de serviço. Restrinja os escopos do client solicitante aos papéis necessários.
3. Confira no access token se o mapeamento de papéis do client entrega `resource_access.loja.roles`. Inclua `loja` na audience com o mapper **Audience** se ele ainda estiver ausente. Sem uma audience destinada à API, o token é rejeitado mesmo quando contém o papel.
4. Configure o serviço com a URL exata do realm, igual ao valor de `iss`, sem barra no final. Em instalações com caminho de contexto, preserve o prefixo como `/auth`. Use HTTPS em produção. HTTP é aceito apenas para loopback.

```sh
export ARARA_KEYCLOAK_ISSUER=https://sso.example.org/realms/comercio
export ARARA_KEYCLOAK_AUDIENCE=loja
export ARARA_KEYCLOAK_CLIENT_ID=loja
unset ARARA_DEV_NO_AUTH
cargo run -- serve
```

O client ID é opcional e por padrão usa o valor de `ARARA_KEYCLOAK_AUDIENCE`. Se a audience da API for outra, informe ambos. O verificador usa a chave pública do realm e dispensa credenciais administrativas e client secret.

Para o recurso gerado em `/produtos`, distribua os papéis conforme a necessidade.

| Método | Caminho | Papel no client |
| --- | --- | --- |
| GET e HEAD | `/produtos` e `/produtos/{id}` | `produtos:read` |
| POST | `/produtos` | `produtos:write` |
| PUT | `/produtos/{id}` | `produtos:write` |
| DELETE | `/produtos/{id}` | `produtos:delete` |

Os caminhos `/docs` e `/openapi.json` ficam públicos por padrão. Para catálogos internos, limite esses caminhos no proxy ou em um filtro global.

Envie um access token obtido pela aplicação cliente. No Swagger UI, selecione **Authorize** e cole somente o valor do access token. Para um teste local com a variável `ACCESS_TOKEN` já preenchida, passe o cabeçalho pela entrada padrão do curl.

```sh
printf 'Authorization: Bearer %s\n' "$ACCESS_TOKEN" |
  curl -i --header @- http://127.0.0.1:3000/produtos
```

Sem token ou com token inválido, a API responde 401 com `WWW-Authenticate: Bearer`. Um token válido sem permissão produz 403. A indisponibilidade de chaves válidas do emissor produz 503. O corpo contém `erro` com uma mensagem genérica.

Com [multi-tenancy](tenants.md), atribua também `tenant:<id>` no mesmo client. Para abrir uma assinatura WebSocket ou SSE, ou emitir o ticket, a API exige a mesma permissão de leitura do recurso. O stream acompanha a expiração do token.

## Proteger uma rota própria

```rust
use arara::{App, axum::Extension, keycloak::{Keycloak, Principal}};

let auth = Keycloak::from_env()?;
let painel = App::new()
    .before(auth.require("realm:auditor"))
    .get("/eu", |Extension(usuario): Extension<Principal>| async move {
        usuario.sub
    });
let app = App::new()
    .get("/health", || async { "ok" })
    .mount("/auditoria", painel.into_router());
```

O filtro `require` protege todas as rotas do subaplicativo. Nesse exemplo, `/auditoria/eu` exige `auditor` em `realm_access.roles` e `/health` permanece público. Sem o prefixo `realm:`, `require` e `authorize` consultam exclusivamente os papéis do client configurado. O CRUD usa `authorize_client`, que interpreta o nome inteiro como um papel literal do client.

Use o par `(issuer, sub)` para identificar o titular nos controles da aplicação. A autorização por papel cobre a operação. Regras de posse de um registro, escopo por órgão ou tenant devem ser aplicadas pela aplicação, inclusive ao escolher chaves de cache.

## Validação e rotação de chaves

O verificador aceita tokens com assinatura RS256, `kid`, `typ` do payload igual a `Bearer`, emissor esperado, audience correspondente, sujeito não vazio e expiração futura. Verifica `nbf` quando presente, sem tolerância de relógio. Sincronize o relógio da API com o do emissor. O limite do token é 32 KiB, sujeito também aos limites de cabeçalhos do proxy e do servidor HTTP.

A API busca o JWKS em `{issuer}/protocol/openid-connect/certs` com limite de 256 KiB e sem redirecionamentos. As chaves são guardadas por até cinco minutos em memória. Um `kid` novo permite recarregar o conjunto, respeitando um intervalo mínimo de cinco segundos entre consultas. Durante esse intervalo, o primeiro pedido com uma chave recém-introduzida pode retornar 401. Chaves expiradas não autorizam pedidos se a atualização falhar.

A verificação local não consulta o estado da sessão no Keycloak. A revogação de uma sessão ou mudança de papéis pode levar até a expiração do access token para surtir efeito. Para reduzir essa janela, configure tokens de curta duração. Se o serviço exigir revogação imediata, adicione verificação de sessão ou introspecção antes de conceder acesso.

## Verificar localmente

```sh
cargo test --locked -p arara --no-default-features --features keycloak --lib keycloak
```

Os testes geram uma chave RSA efêmera e simulam o endpoint de certificados em loopback. Exercitam assinatura alterada, audience, emissor, expiração, papéis, rotação e falhas ao carregar chaves.

Consulte as referências oficiais do Keycloak sobre [o endpoint de certificados](https://www.keycloak.org/securing-apps/oidc-layers), [a administração de papéis e escopos](https://www.keycloak.org/docs/latest/server_admin/) e [os mapeadores de protocolo](https://www.keycloak.org/admin-api/protocol-mappers).
