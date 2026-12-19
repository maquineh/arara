# Configure authentication

**English** · [Português (Brasil)](pt-BR/login.md) · [All guides](README.md)

## Run with a real provider

1. Register a confidential web client with the provider. For OIDC, use the Authorization Code flow and register the **exact** callback URL shown in the table. Configure one provider at a time when verifying your environment.
2. Set `APP_ORIGIN` to the canonical public origin without a trailing slash or path, such as `https://app.example.org`. The example listens on `127.0.0.1:3000`. For remote access, terminate TLS at a local reverse proxy and forward requests to that port. Restrict the host accepted by the proxy and preserve the browser's origin. Plain HTTP is accepted only on loopback.
3. Generate a 32-byte key once with `openssl rand -base64 32`. Save the result in a secret manager and inject it as `ARARA_IDENTITY_KEY`. Rotating this key without a migration breaks the link between identities and their existing records. The demo uses a temporary key only with an in-memory database.
4. Set the variables for at least one provider in the table. In development, you can copy `.env.example` to `.env`, edit it, then run `set -a`, `. ./.env` and `set +a` in Bash. Load only files you control, with correctly quoted values and restricted permissions. Even empty provider variables trigger configuration validation.
5. Start the example with `cargo run --locked --example login`. Add `--features postgres`, `--features oracle` or `--features openid2` as needed. Choose the [identity database](identidades-sql.md) before the first sign-in.

All callback examples use `https://app.example.org` as the application origin.

| Provider | Variables for the example | Registered callback |
| --- | --- | --- |
| Google | `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` | `https://app.example.org/auth/google/callback` |
| GitLab | `GITLAB_CLIENT_ID`, `GITLAB_CLIENT_SECRET`, optional `GITLAB_ISSUER` | `https://app.example.org/auth/gitlab/callback` |
| gov.br | `GOVBR_CLIENT_ID`, `GOVBR_CLIENT_SECRET`, `GOVBR_ENV` | `https://app.example.org/auth/govbr/callback` |
| Generic OIDC, including Keycloak | `OIDC_ISSUER`, `OIDC_CLIENT_ID`, `OIDC_CLIENT_SECRET` | `https://app.example.org/auth/oidc/callback` |
| Restricted OpenID 2.0 | `OPENID2_ENDPOINT`, `OPENID2_PREFIX` | [Legacy callback requirements](openid2.md) |

### Network timeouts

The OIDC client allows 4 seconds to connect and 8 seconds per request. The external sign-in example and discovery test read `ARARA_OIDC_CONNECT_MS` and `ARARA_OIDC_REQUEST_MS` in milliseconds. Both must be positive integers and the connection timeout must fit within the total request timeout. The local demo uses the defaults. In your own application, call `provider.http_timeouts_from_env()?` or configure each provider explicitly.

```rust
use arara::auth::{AuthError, Provider};
use std::time::Duration;

fn emissor(id: &str, segredo: &str) -> Result<Provider, AuthError> {
    Provider::google(id, segredo)
        .http_timeouts(Duration::from_secs(15), Duration::from_secs(30))
}
```

Discovery and key retrieval are separate requests. Check the overall route and proxy timeouts too. Raising the limit on individual calls does not automatically extend the server timeout.

### Google and GitLab

Use the `openid email profile` scopes. On GitLab.com, the default issuer is `https://gitlab.com`. For GitLab Self-Managed, check the `issuer` field in the installation's public discovery document. For PRODAM, check `https://git.prodam.am.gov.br/.well-known/openid-configuration` from an authorized network. GitLab sign-in tests for this release covered GitLab.com only. Avoid requesting repository scopes for authentication alone.

### gov.br

The default environment is `GOVBR_ENV=homologacao`, with issuer `https://sso.staging.acesso.gov.br/`. For production, set `GOVBR_ENV=producao` and provide the corresponding credentials. The production issuer is `https://sso.acesso.gov.br/`. The trailing slash is part of both issuer identifiers. The example requires HTTPS for this provider.

Also register `https://app.example.org/` as the logout return URL. If the session used gov.br for sign-in or identity linking, local sign-out redirects the browser to the gov.br logout endpoint with this fixed destination. Google, GitLab, generic OIDC and OpenID 2.0 use local sign-out.

The default scopes follow the integration guide and include `openid email profile govbr_confiabilidades govbr_confiabilidades_idtoken`. Restrict `GOVBR_SCOPES` to the scopes approved for and required by the service. The framework always includes `openid`. Check your approved scopes even if the discovery document lists a different set from the guide.

The example authenticates with the ID token. It does not call APIs with the access token or enforce bronze, silver, gold or MFA requirements. If your service requires any of these, validate the relevant tokens and attributes according to the integration guide and enforce a specific policy before granting access. The sample interface still needs a visual identity review and formal approval by the agency.

### Generic OIDC

Use the exact issuer of the realm, such as `https://id.example.org/realms/prodam`, including any server path prefix. Omit the authorization endpoint and the discovery suffix. The client expects Discovery and JWKS, HTTP Basic client authentication, PKCE S256 and RS256 or RS512 ID tokens for a single audience. Register only issuers trusted by your administrators. Install the corporate CA in the trust store when necessary.

## HTTP contract

| Method and path | Result |
| --- | --- |
| GET `/auth/providers` | Names of configured providers |
| GET `/auth/{nome}/login` | Starts sign-in and redirects to the provider. Returns 409 if a session is already active |
| GET `/auth/{nome}/callback` | Validates the callback, establishes a session and redirects to `/` |
| GET `/auth/me` | Returns `user_id`, `provider`, `providers` and `csrf_token`, or 401 without a session |
| POST `/auth/{nome}/link` | Starts linking another identity. Requires a recent session and CSRF protection |
| POST `/auth/logout` | Revokes the local session, clears cookies and redirects. Requires CSRF protection |

To link an identity or sign out, send the value from `/auth/me` in the `X-CSRF-Token` header or the `csrf_token` field of a URL-encoded form. Other protected routes that use write methods require the header. If the browser sends an `Origin` header, it must match `APP_ORIGIN`. Keep the UI on the same origin. CORS settings on other routes do not affect this check. The example uses a form to navigate the browser to the provider.

## Sessions and identity linking

- Authorization state is single-use and valid for five minutes. A random cookie correlates the callback with the browser. Each browser can have one pending flow at a time. The latest attempt replaces the previous cookie.
- The OIDC client validates the signature, issuer, audience, expiration, issue time and nonce. It also checks `azp` and `at_hash` when present. The Discovery and JWKS cache lasts five minutes. Unexpected key rotation may require a retry after the cache expires.
- The local account has a random ID. The database stores the issuer and an HMAC-SHA256 of the subject scoped to that issuer. This avoids storing a plaintext Brazilian taxpayer number (CPF) when gov.br includes it in `sub`. Matching email addresses never merge accounts. The framework keeps ID tokens and access tokens out of the browser.
- To use two providers for the same account, sign in with the first and select **Vincular** (Link) before signing in independently with the second. The local sign-in must be no more than ten minutes old. Credentials already linked to another account produce a 409 response. This initial implementation does not support transfers, merges or unlinking.
- Linking refreshes the cookie and CSRF token without extending the session. Sessions last one hour by default. The builder accepts a `session_ttl` from one second to one day. Cookies use HttpOnly and SameSite=Lax. Under HTTPS, they also use Secure and the `__Host-` prefix.
- `auth.protect` accepts all registered providers. When an operation requires a specific authentication source, use `auth.require_provider("govbr", rotas)?`. This checks which provider started the session. Linking an identity does not elevate privileges in the current session.
- Sessions and pending flows live in memory, with limits of 16,384 sessions and 4,096 pending flows per process. A restart ends all sessions. Before distributing traffic across replicas, configure session affinity that includes the callback or implement shared storage with atomic consumption.
- Before deploying to production, apply rate limits at the proxy, disable logging of query strings, cookies and tokens at every layer, synchronize clocks and review access policies. Test consent denial, expiration, key rotation, session loss and sign-out with every registered client.

## Official references

- [OpenID Connect Core, ID token validation](https://openid.net/specs/openid-connect-core-1_0.html#IDTokenValidation)
- [RFC 9700, OAuth 2.0 security best current practice](https://www.rfc-editor.org/rfc/rfc9700.html)
- [Google OpenID Connect](https://developers.google.com/identity/openid-connect/openid-connect?hl=pt-BR)
- [GitLab as an identity provider](https://docs.gitlab.com/integration/openid_connect_provider/)
- [Login Único gov.br integration guide](https://acesso.gov.br/roteiro-tecnico/iniciarintegracao.html)
- [gov.br discovery in staging](https://sso.staging.acesso.gov.br/.well-known/openid-configuration) and [production](https://sso.acesso.gov.br/.well-known/openid-configuration)
