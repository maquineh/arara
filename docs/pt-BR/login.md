# Configurar a autenticação

[English](../login.md) · **Português (Brasil)** · [Todos os guias](README.md)

## Executar com um provedor real

1. Cadastre um cliente web confidencial no provedor. Para OIDC, use Authorization Code e registre o callback **exato** da tabela. Configure um provedor por vez se estiver validando o ambiente.
2. Defina `APP_ORIGIN` com a origem pública canônica, sem barra final ou caminho, por exemplo `https://app.example.org`. O exemplo escuta em `127.0.0.1:3000`. Para acesso remoto, termine TLS num proxy reverso local e encaminhe as requisições a essa porta. Restrinja o host aceito no proxy e preserve a origem do navegador. HTTP simples é aceito apenas em loopback.
3. Gere uma vez uma chave de 32 bytes com `openssl rand -base64 32`. Guarde o resultado em um cofre de segredos e injete-o como `ARARA_IDENTITY_KEY`. A troca dessa chave sem migração separará as identidades dos registros antigos. A demonstração usa chave temporária somente com banco em memória.
4. Injete as variáveis de pelo menos uma linha da tabela. Em desenvolvimento, uma opção é copiar `.env.example` para `.env`, editar o arquivo e executar `set -a`, `. ./.env` e `set +a` no Bash. Carregue apenas arquivos sob seu controle, com valores corretamente citados e permissões restritas. Variáveis vazias de um provedor ativam a validação de sua configuração.
5. Inicie com `cargo run --locked --example login`. Escolha `--features postgres`, `--features oracle` ou `--features openid2` se necessário. Selecione o [banco de vínculos](identidades-sql.md) antes do primeiro login.

Considere `https://app.example.org` a origem de exemplo em todos os callbacks abaixo.

| Provedor | Variáveis para o exemplo | Retorno registrado |
| --- | --- | --- |
| Google | `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` | `https://app.example.org/auth/google/callback` |
| GitLab | `GITLAB_CLIENT_ID`, `GITLAB_CLIENT_SECRET`, `GITLAB_ISSUER` opcional | `https://app.example.org/auth/gitlab/callback` |
| gov.br | `GOVBR_CLIENT_ID`, `GOVBR_CLIENT_SECRET`, `GOVBR_ENV` | `https://app.example.org/auth/govbr/callback` |
| OIDC genérico, inclusive Keycloak | `OIDC_ISSUER`, `OIDC_CLIENT_ID`, `OIDC_CLIENT_SECRET` | `https://app.example.org/auth/oidc/callback` |
| OpenID 2.0 restrito | `OPENID2_ENDPOINT`, `OPENID2_PREFIX` | [Regras de retorno do legado](openid2.md) |

### Tempo de espera da rede

O cliente OIDC usa 4 segundos para conectar e 8 segundos por requisição. O exemplo de login externo e o teste de descoberta leem `ARARA_OIDC_CONNECT_MS` e `ARARA_OIDC_REQUEST_MS`, em milissegundos. Ambos devem ser inteiros positivos e a espera de conexão deve caber no tempo total da requisição. O login local de demonstração usa os limites padrão. Em aplicações próprias, opte por `provider.http_timeouts_from_env()?` ou configure cada provedor explicitamente.

```rust
use arara::auth::{AuthError, Provider};
use std::time::Duration;

fn emissor(id: &str, segredo: &str) -> Result<Provider, AuthError> {
    Provider::google(id, segredo)
        .http_timeouts(Duration::from_secs(15), Duration::from_secs(30))
}
```

A descoberta e a consulta de chaves são requisições distintas. Confira também o limite total da rota e do proxy. Um teto maior em cada chamada não prolonga automaticamente o limite do servidor.

### Google e GitLab

Use os escopos `openid email profile`. No GitLab.com, o emissor padrão é `https://gitlab.com`. Para GitLab Self-Managed, confira o campo `issuer` do documento público da instalação. Para a PRODAM, verifique o documento publicado em `https://git.prodam.am.gov.br/.well-known/openid-configuration` a partir da rede autorizada. O teste desta versão usou só o GitLab.com. Não solicite escopos de repositório apenas para autenticar.

### gov.br

O ambiente padrão é `GOVBR_ENV=homologacao` com emissor `https://sso.staging.acesso.gov.br/`. Para produção configure `GOVBR_ENV=producao` com as credenciais correspondentes. O emissor de produção é `https://sso.acesso.gov.br/`. A barra final faz parte dos dois emissores. O exemplo exige HTTPS para esse provedor.

Registre também o retorno de logout `https://app.example.org/`. Se a sessão tiver autenticado ou vinculado pelo gov.br, a saída local redireciona o navegador ao logout do gov.br com esse destino fixo. Google, GitLab, OIDC genérico e OpenID 2.0 têm logout local.

Os escopos iniciais seguem o roteiro de integração e incluem `openid email profile govbr_confiabilidades govbr_confiabilidades_idtoken`. Restrinja `GOVBR_SCOPES` aos escopos autorizados e necessários ao serviço. O framework sempre inclui `openid`. Confira os escopos aprovados mesmo se o documento de descoberta listar um conjunto diferente do roteiro.

O exemplo usa o ID token para autenticar. Ele não utiliza o access token para consultar APIs nem implementa regras de nível bronze, prata, ouro ou MFA. Se o serviço exigir essas condições, valide os tokens e atributos correspondentes conforme o roteiro e aplique uma política específica antes de conceder acesso. A interface de exemplo ainda precisa passar pela revisão de identidade visual e pela homologação do órgão.

### OIDC genérico

Use o emissor exato do realm, por exemplo `https://id.example.org/realms/prodam`, incluindo eventual prefixo do servidor. Não forneça a URL do endpoint de autorização nem o sufixo de descoberta. O cliente espera Discovery e JWKS, autenticação do cliente por Basic, PKCE S256 e ID tokens RS256 ou RS512 para uma audiência. Cadastre apenas emissores administrativamente confiáveis. Instale a CA corporativa no repositório de confiança quando necessário.

## Contrato HTTP

| Método e caminho | Resultado |
| --- | --- |
| GET `/auth/providers` | Nomes dos provedores configurados |
| GET `/auth/{nome}/login` | Inicia o login e redireciona ao provedor. Com sessão ativa, devolve 409 |
| GET `/auth/{nome}/callback` | Valida o retorno, estabelece sessão e redireciona para `/` |
| GET `/auth/me` | `user_id`, `provider`, `providers` e `csrf_token`. Sem sessão devolve 401 |
| POST `/auth/{nome}/link` | Inicia o vínculo de outra identidade. Exige sessão recente e proteção CSRF |
| POST `/auth/logout` | Revoga a sessão local, remove os cookies e redireciona. Exige proteção CSRF |

Para vincular ou sair, envie `X-CSRF-Token` ou o campo `csrf_token` em formulário URL-encoded, usando o valor de `/auth/me`. As demais rotas protegidas com métodos de escrita exigem o cabeçalho. Se o navegador enviar `Origin`, o valor deverá coincidir com `APP_ORIGIN`. Mantenha a UI na mesma origem. CORS em outras rotas não muda essa validação. No exemplo, um formulário faz a navegação completa até o provedor.

## Sessões e vínculo

- O estado de autorização é de uso único e vale por cinco minutos. Um cookie aleatório correlaciona o retorno com o navegador. Cada navegador mantém um fluxo pendente por vez. A última tentativa substitui o cookie anterior.
- O cliente OIDC valida assinatura, emissor, audiência, expiração, data de emissão e nonce, além de `azp` e `at_hash` quando presentes. O cache de Discovery e JWKS dura cinco minutos. Uma rotação inesperada de chave pode requerer nova tentativa depois da expiração do cache.
- A conta local usa um identificador aleatório. O banco guarda o emissor e um HMAC-SHA256 do sujeito contextualizado pelo emissor. Isso evita guardar em claro o CPF que pode aparecer no `sub` do gov.br. E-mails coincidentes não unem contas. O framework não devolve ID token ou access token ao navegador.
- Para entrar com dois provedores na mesma conta, entre pelo primeiro e use **Vincular** antes de efetuar um login independente pelo segundo. A sessão precisa ter até dez minutos desde o login local. Credenciais já associadas a outra conta produzem 409. A versão inicial não transfere, mescla nem desvincula contas.
- O vínculo renova o cookie e o token CSRF sem prorrogar a sessão. A sessão padrão dura uma hora. O builder aceita `session_ttl` de um segundo a um dia. O cookie é HttpOnly, SameSite=Lax e, sob HTTPS, Secure com prefixo `__Host-`.
- `auth.protect` aceita todos os provedores cadastrados. Para uma operação que exige uma fonte de autenticação específica, use `auth.require_provider("govbr", rotas)?`. Isso verifica qual provedor iniciou a sessão. Vincular uma identidade não eleva as permissões da sessão em curso.
- Sessões e fluxos pendentes residem em memória, com limites de 16.384 e 4.096 por processo. Reiniciar o processo encerra sessões. Em múltiplas réplicas, use afinidade de sessão incluindo o callback ou implemente armazenamento compartilhado com consumo atômico antes de distribuir o tráfego.
- Antes de produção, aplique limites de tráfego no proxy, desabilite o registro de query strings, cookies e tokens em todas as camadas, sincronize os relógios e revise as políticas de acesso. Teste também negação de consentimento, expiração, rotação de chaves, perda de sessão e logout com cada cliente cadastrado.

## Referências oficiais

- [OpenID Connect Core, validação do ID token](https://openid.net/specs/openid-connect-core-1_0.html#IDTokenValidation)
- [RFC 9700, práticas de segurança do OAuth 2.0](https://www.rfc-editor.org/rfc/rfc9700.html)
- [Google OpenID Connect](https://developers.google.com/identity/openid-connect/openid-connect?hl=pt-BR)
- [GitLab como provedor de identidade](https://docs.gitlab.com/integration/openid_connect_provider/)
- [Login Único gov.br, roteiro de integração](https://acesso.gov.br/roteiro-tecnico/iniciarintegracao.html)
- [Descoberta gov.br em homologação](https://sso.staging.acesso.gov.br/.well-known/openid-configuration) e [produção](https://sso.acesso.gov.br/.well-known/openid-configuration)
