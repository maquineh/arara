# Limite distribuído de requisições

[English](../rate-limit.md) · **Português (Brasil)** · [Todos os guias](README.md)

Para permitir até 60 requisições por minuto, configure o mesmo servidor Redis, banco lógico, prefixo, limite e duração em todas as réplicas. Use um prefixo diferente para cada aplicação e ambiente.

```sh
export ARARA_REDIS_URL=redis://127.0.0.1:6379/0
export ARARA_REDIS_PREFIX=loja:dev
export ARARA_RATE_LIMIT=60
export ARARA_RATE_WINDOW_SECONDS=60
```

`ARARA_RATE_LIMIT` aceita inteiros de 1 a 4294967295. Remova a variável para desativar o limitador. Se informado, o limite exige `ARARA_REDIS_URL`. Uma janela dura de 1 a 86400 segundos, com padrão de 60. Valores vazios ou inválidos impedem a inicialização. A configuração de conexão e de prefixo segue as regras do [cache Redis](redis.md).

## Contagem e respostas HTTP

O Redis mantém uma janela fixa por combinação de tenant, principal e recurso. A primeira requisição inicia o prazo. Cada requisição aceita pelo limitador consome uma unidade, inclusive se o handler encontrar um erro depois. Um pedido excedente não estende a janela. Como em qualquer janela fixa, um cliente pode concentrar requisições no final de uma janela e no início da próxima.

| Cabeçalho | Valor |
| --- | --- |
| `X-RateLimit-Limit` | Orçamento da janela |
| `X-RateLimit-Remaining` | Unidades restantes após esta decisão |
| `X-RateLimit-Reset` | Instante de renovação em segundos Unix, calculado com o relógio do Redis e arredondado para cima |
| `Retry-After` | Em HTTP 429, segundos até uma nova tentativa, com mínimo de 1 |

O excesso devolve **429**. Se não for possível consultar a cota em até 500 ms, o pedido termina com **503**. Nessa situação a aplicação não presume que ainda existem unidades, mesmo quando o cache de leitura permitiria consultar o banco. Uma operação que atingiu o limite de espera ainda pode ter consumido uma unidade no servidor.

## Filtro em rotas próprias

Ative a feature `redis`. A função a seguir recebe um subaplicativo cujo primeiro filtro autentica o pedido, verifica o acesso ao tenant e insere uma extensão `Identity`. O limitador deve rodar antes de consultar o cache e executar o handler. Monte o subaplicativo apenas nas rotas que compartilham a política.

```rust
use arara::{App, IntoResponse, axum::http::StatusCode, rate_limit::RateLimiter};

#[derive(Clone)]
struct Identity { tenant: String, subject: String }

fn reports(app: App, limiter: RateLimiter) -> App {
    app.middleware(move |request, next| {
        let limiter = limiter.clone();
        async move {
            let Some(id) = request.extensions().get::<Identity>().cloned() else {
                return StatusCode::UNAUTHORIZED.into_response();
            };
            match limiter.check(&id.tenant, &id.subject, "relatorios").await {
                Ok(quota) => {
                    let mut response = next.run(request).await;
                    quota.apply(response.headers_mut());
                    response
                }
                Err(error) => error.into_response(),
            }
        }
    }).get("/relatorios", || async { "ok" })
}
```

Crie o limitador uma vez com `RateLimiter::from_env()?` ou `RateLimiter::new(url, prefix, 60, 60)?`. O primeiro retorna `Option<RateLimiter>`. O segundo exige uma política explícita. Os clones compartilham a conexão multiplexada. O exemplo acima também é compilado pelo Rustdoc em [src/rate_limit.rs](../../src/rate_limit.rs).

Use uma identidade estável e verificada, como o emissor e o `sub` autenticados pelo [Keycloak](keycloak.md). Identifique o recurso por um nome constante. Usar a URL completa como chave permitiria criar outras cotas mudando parâmetros ou IDs. Para uma cota compartilhada entre todos os usuários de um tenant, use uma constante para `principal`. Em endpoints públicos, um IP só representa o cliente quando obtido da conexão direta ou de um proxy confiável que sobrescreve os cabeçalhos encaminhados. O limitador não interpreta `X-Forwarded-For`.

## Operação e teste

Uma chamada [EVAL](https://redis.io/docs/latest/develop/programmability/eval-intro/) executa a decisão de forma atômica para uma chave. Libere `EVAL`, `GET`, `SET`, `INCR`, `PTTL` e `TIME` na ACL usada pelo serviço, além dos comandos de conexão. As chaves usam o prefixo seguido de `:rate:v1:` e de um resumo SHA-256 dos três identificadores. O Redis guarda o contador e o prazo. Reserve memória para as cotas. A expulsão de uma chave, a limpeza do banco ou a perda de dados em failover pode reiniciar uma janela antes da hora.

Para testar, execute o comando abaixo com um Redis descartável. O teste usa dois clientes independentes, emite 64 requisições concorrentes para uma cota de oito e verifica o isolamento dos tenants, dos usuários e dos recursos. Em seguida, confere a expiração e a renovação da janela.

```sh
ARARA_REDIS_TEST_URL=redis://127.0.0.1:16379/0 \
  cargo test --locked -p arara --no-default-features --features redis \
  --lib rate_limit::tests::redis_live -- --ignored
```
