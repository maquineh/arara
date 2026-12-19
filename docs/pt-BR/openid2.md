# OpenID Authentication 2.0 em ambiente fechado

[English](../openid2.md) · **Português (Brasil)** · [Todos os guias](README.md)

Use esta opção só para integrar um provedor legado sob controle administrativo. Google, GitLab e gov.br usam os adaptadores OpenID Connect (OIDC) descritos no [README](../../README.md). OpenID 2.0 tem um fluxo próprio e não fornece um ID token JWT.

## Ativação

Habilite a feature opcional `openid2`. Ela já inclui `auth`. O comando abaixo executa os testes com um provedor local, sem credenciais externas.

```sh
cargo test --locked --features openid2 --lib auth::legacy
```

O exemplo registra um provedor chamado `legado`. Substitua os domínios de exemplo e injete uma chave aleatória estável de 32 bytes pelo gerenciador de segredos da aplicação.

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

Monte as rotas com `App::new().merge(auth.routes())`. Use `GET /auth/legado/login` para entrar ou `POST /auth/legado/link` com sessão recente e token CSRF para vincular. Consulte `GET /auth/me` para conferir o vínculo.

O provedor deve permitir o domínio `https://app.example.org/` como `realm` e devolver o usuário por GET a `https://app.example.org/auth/legado/callback`. O parâmetro de correlação `state` precisa permanecer na URL de retorno e no campo assinado `openid.return_to`.

## Contrato com o provedor

O operador deve confirmar que o endpoint controla **todos** os identificadores do prefixo cadastrado e que eles nunca serão reciclados. A configuração exige URLs HTTPS canônicas da mesma origem, sem credenciais, escapes no caminho, parâmetros ou fragmentos. O prefixo termina em barra. O identificador termina com um segmento de 1 a 255 caracteres ASCII formado por letras, números, ponto, hífen, sublinhado ou til. Os valores `.` e `..` são recusados.

O perfil aceita `https://id.example.org/pessoas/alice` quando o OP informa o mesmo valor em `claimed_id` e `identity`. Recusa delegação, identificadores de terceiros, respostas não solicitadas e caminhos aninhados. Nenhum campo de e-mail ou de perfil é usado como prova de identidade. A chave lógica combina o emissor `openid2:<endpoint>` e o identificador verificado. O repositório recebe um HMAC do identificador.

Este é um **subconjunto fechado** do protocolo. A autoridade para o prefixo é cadastrada pelo administrador. O cliente não implementa descoberta dinâmica por Yadis, XRDS ou HTML descrita nas seções 7.3 e 11.2 da [especificação OpenID Authentication 2.0](https://openid.net/specs/openid-authentication-2_0.html). Não o utilize em um cenário de descoberta pública, identidades delegadas ou provedores escolhidos pelo usuário.

## Validação e limites operacionais

1. O navegador recebe `checkid_setup` com seleção de identidade no provedor. O Arara confere o fluxo de uso único e o navegador de origem no retorno.
2. A validação rejeita parâmetros duplicados e exige `id_res`, namespace 2.0, endpoint e retorno exatos, nonce recente e a lista de campos assinados exigida pela seção 10.1.
3. O servidor envia `check_authentication` por POST exclusivamente ao endpoint cadastrado, com tempo limite de seis segundos e sem seguir redirecionamentos. A sessão depende de uma resposta HTTP 200, com o namespace correto e `is_valid:true`. O cliente não negocia chaves de associação.
4. O nonce admite até cinco minutos de idade e até um minuto de diferença de relógio para o futuro. Há uma segunda verificação local contra repetição, compartilhada pelos clones do mesmo provedor. Ao atingir 8.192 nonces ativos a aplicação recusa novos retornos até que algum expire.

O registro de nonces fica na memória do processo. O provedor também precisa bloquear reuso conforme a seção 11.4.2.1. Mantenha os relógios sincronizados. Os testes simulam a verificação direta e a repetição concorrente. A interoperabilidade com o seu provedor requer um ensaio de homologação.
