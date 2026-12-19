# OpenID Authentication 2.0 in a controlled environment

**English** · [Português (Brasil)](pt-BR/openid2.md) · [All guides](README.md)

Use this option only to integrate a legacy provider under your administrative control. Google, GitLab and gov.br use the OpenID Connect (OIDC) adapters described in the [README](../README.md). OpenID 2.0 has its own flow and does not issue a JWT ID token.

## Enable OpenID 2.0

Enable the optional `openid2` feature. It includes `auth`. The following command runs the tests with a local provider and no external credentials.

```sh
cargo test --locked --features openid2 --lib auth::legacy
```

The example registers a provider named `legado`. Replace the example domains and inject a stable, randomly generated 32-byte key through the application's secret manager.

```rust
use arara::auth::{Auth, AuthError, OpenId2, SqliteStore};

fn configurar(chave: [u8; 32]) -> Result<Auth, AuthError> {
    let provedor = OpenId2::new(
        "legado",
        "https://id.example.org/openid",
        "https://id.example.org/pessoas/",
    )?;
    Auth::builder(
        "https://app.example.org",
        chave,
        SqliteStore::open("contas.sqlite")?,
    )
    .openid2(provedor)
    .build()
}
```

Mount the routes with `App::new().merge(auth.routes())`. Use `GET /auth/legado/login` to sign in or `POST /auth/legado/link` with a recent session and a CSRF token to link an identity. Check the link with `GET /auth/me`.

The provider must allow `https://app.example.org/` as the `realm` and return the user via GET to `https://app.example.org/auth/legado/callback`. The `state` correlation parameter must remain in the callback URL and in the signed `openid.return_to` field.

## Provider contract

The operator must confirm that the endpoint controls **every** identifier under the registered prefix and that identifiers will never be reassigned. Configuration requires canonical HTTPS URLs on the same origin, with no credentials, path escapes, parameters or fragments. The prefix ends with a slash. The identifier ends with a single segment of 1 to 255 ASCII characters drawn from letters, digits, periods, hyphens, underscores and tildes. The values `.` and `..` are rejected.

This profile accepts `https://id.example.org/pessoas/alice` when the OpenID Provider (OP) supplies that exact value in both `claimed_id` and `identity`. It rejects delegation, third-party identifiers, unsolicited responses and nested paths. Email and profile fields never serve as proof of identity. The logical key combines the `openid2:<endpoint>` issuer and the verified identifier. The store receives an HMAC of the identifier.

This implementation supports a **closed subset** of the protocol. An administrator registers the authority for the prefix. The client does not implement dynamic discovery through Yadis, XRDS or HTML as described in sections 7.3 and 11.2 of the [OpenID Authentication 2.0 specification](https://openid.net/specs/openid-authentication-2_0.html). Avoid using it for public discovery, delegated identities or user-selected providers.

## Validation and operational limits

1. The browser receives `checkid_setup` with identity selection at the provider. On callback, Arara checks the single-use flow and the originating browser.
2. Validation rejects duplicate parameters and requires `id_res`, the 2.0 namespace, exact endpoint and return URLs, a recent nonce and the list of signed fields required by section 10.1.
3. The server sends `check_authentication` by POST only to the registered endpoint, with a six-second timeout and no redirects. A session requires an HTTP 200 response with the correct namespace and `is_valid:true`. The client does not negotiate association keys.
4. A nonce may be up to five minutes old or up to one minute ahead of the local clock. A second, local replay check is shared by clones of the same provider. At 8,192 active nonces, the application rejects new callbacks until a nonce expires.

The nonce registry lives in process memory. The provider must also block reuse as required by section 11.4.2.1. Keep clocks synchronized. The tests simulate direct verification and concurrent replay. Run an acceptance test with your own provider to verify interoperability.
