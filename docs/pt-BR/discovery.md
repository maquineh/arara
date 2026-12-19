# Descoberta de serviços e circuit breaker

[English](../discovery.md) · **Português (Brasil)** · [Todos os guias](README.md)

A feature `discovery` fornece dois módulos. `arara::discovery` reúne destinos definidos pela aplicação e registros temporários no Redis. `arara::circuit` protege operações assíncronas, inclusive chamadas que usam um cliente próprio.

A partir da v0.9, `Discovery::from_env` também lê as [políticas de resiliência](policies.md) e as [credenciais de cliente mTLS](mesh.md). Para configuração em Rust, use `with_resilience` e `with_mtls` antes de clonar o catálogo ou registrá-lo na aplicação.

## Rodar o exemplo local

O [exemplo](../../examples/discovery.rs) abre um catálogo com `GET /health` na porta 3101 e um gateway na porta 3100. Para testar sem Redis, use a configuração estática.

```sh
ARARA_SERVICES=catalogo=http://127.0.0.1:3101 \
  cargo run --locked --no-default-features --features discovery --example discovery
```

Em outro terminal, execute `curl -i http://127.0.0.1:3100/check`. O gateway responde **200** quando o catálogo responde com sucesso e **503** quando a consulta falha. Encerre com Ctrl+C.

Para testar o registro dinâmico, use um Redis de desenvolvimento e rode o mesmo exemplo sem `ARARA_SERVICES`. O processo anuncia o catálogo e renova sua inscrição enquanto está ativo.

```sh
ARARA_DISCOVERY_URL=redis://127.0.0.1:6379/0 \
ARARA_DISCOVERY_PREFIX=loja:dev \
ARARA_SERVICE_NAME=catalogo \
ARARA_SERVICE_URL=http://127.0.0.1:3101 \
ARARA_SERVICE_TTL_SECONDS=15 \
  cargo run --locked --no-default-features --features discovery --example discovery
```

## Integrar com a aplicação

Nas APIs geradas, o comando `serve` já carrega as variáveis abaixo. Ele registra a descoberta na injeção de dependências, compartilha a mesma instância com o Arara Admin quando habilitado e encerra o registro ao receber o sinal de saída. Para habilitar o código cliente em um handler próprio, injete `Inject<Discovery>` nessa aplicação.

Construa uma única instância de `Discovery` e compartilhe seus clones. A configuração é lida por `Discovery::from_env()?`. Sem fontes de descoberta, um aplicativo que não anuncia serviço recebe `None`. Consumidores só precisam das fontes. Para publicar a própria instância, configure nome e URL e conserve o handle de registro.

```rust
use arara::{App, discovery::Discovery};

async fn serve(app: App) -> Result<(), Box<dyn std::error::Error>> {
    let discovery = Discovery::from_env()?.ok_or("configure a descoberta")?;
    let registration = discovery.start_registration_from_env().await?;
    let result = app.service(discovery).run("127.0.0.1:3000").await;
    if let Some(registration) = registration {
        registration.shutdown().await?;
    }
    result?;
    Ok(())
}
```

Nos handlers, extraia `d: Inject<Discovery>`. A chamada `d.get("catalogo", "/health").await` seleciona a próxima origem e aplica o circuito. `lookup("catalogo")` retorna as origens únicas em ordem estável. `resolve("catalogo")` avança a rotação sem fazer HTTP. Os clones compartilham a rotação e o estado do circuito por serviço no mesmo processo. O [exemplo](../../examples/discovery.rs) mostra como aguardar Ctrl+C para encerrar o registro.

| Variável | Uso |
| --- | --- |
| `ARARA_SERVICES` | Pares separados por vírgulas. Repita o nome para distribuir chamadas, como em `catalogo=https://a.example,catalogo=https://b.example`. |
| `ARARA_DISCOVERY_URL` | Conexão Redis dedicada à descoberta. Obrigatória para anunciar serviços. |
| `ARARA_DISCOVERY_PREFIX` | Prefixo padrão `arara`. As réplicas de um ambiente devem usar o mesmo prefixo e banco lógico. |
| `ARARA_SERVICE_NAME` | Até 63 caracteres ASCII. Comece com letra ou dígito. Também são aceitos ponto, hífen e sublinhado nas posições seguintes. |
| `ARARA_SERVICE_URL` | Origem HTTPS, sem credenciais, caminho, query ou fragmento. HTTP é aceito em loopback e localhost para desenvolvimento. |
| `ARARA_SERVICE_TTL_SECONDS` | Validade de 1 a 3600 segundos. Padrão de 30 segundos. |

Para controle manual, chame `d.register(nome, origem, 30).await?`, depois `lease.renew().await?` e `lease.remove().await?`. A renovação manual de uma inscrição vencida devolve `Error::Expired`. Para renovação automática, use `lease.heartbeat()`. O worker tenta renovar a cada terço do TTL e volta a publicar após perda da inscrição. Descartar o handle interrompe a renovação. Uma saída abrupta deixa a inscrição visível até vencer. Uma origem fixa permanece disponível mesmo quando o registro dinâmico da mesma origem expira.

## Falhas e recuperação

O circuito padrão abre após três erros consecutivos. Durante 15 segundos, recusa a operação. Depois admite uma única sonda. Um sucesso fecha o circuito. Falha, timeout ou cancelamento da sonda iniciam nova espera. Respostas atrasadas de antes da abertura não alteram o estado atual. O painel pode consultar `d.snapshot().await?` para obter nome, número de origens, estado (`closed`, `open` ou `half_open`) e total de falhas por serviço ativo. A lista omite URLs.

O GET tem prazo padrão de três segundos, incluindo a leitura do corpo, e limite de 1 MiB. Erros de transporte, prazo excedido e HTTP 5xx contam como falhas. Respostas 4xx são devolvidas ao chamador. Um corpo muito grande produz `Error::BodyLimit` sem penalizar o circuito. O cliente não segue redirecionamentos nem usa proxies do ambiente.

Para alterar os limites, passe a política para `Discovery::new`. Para operações independentes, mantenha um `CircuitBreaker` por dependência e chame `breaker.call(|| minha_operacao()).await`. A operação deve ser assíncrona e retornar `Result`. Apenas `Err` e timeout contam como falha. Cancelar a espera local não reverte efeitos no servidor.

```rust
use arara::{circuit::CircuitPolicy, discovery::Discovery};
use std::time::Duration;

let policy = CircuitPolicy::new(5, Duration::from_secs(10), Duration::from_secs(2))?;
let d = Discovery::new(None, "loja", Some("catalogo=https://api.example"), policy)?;
```

## Operação do registro

Cada consulta dinâmica lê as inscrições ativas do Redis. O script Lua usa o relógio do servidor e remove inscrições vencidas antes de consultar ou atualizar o conjunto ordenado `<prefixo>:discovery:v1`. O limite é de 1024 inscrições por prefixo. Registros simultâneos da mesma origem têm identificadores independentes. Erro do Redis ou prazo de 500 ms excedido interrompe a consulta, inclusive na configuração mista. Esse erro não entra na contagem do serviço de destino.

Restrinja a escrita no registro aos processos confiáveis. Para conexões remotas use `rediss://` e controle o tráfego de saída. As credenciais devem vir de um gerenciador de segredos. O script requer `EVAL`, `TIME`, `ZREMRANGEBYSCORE`, `ZRANGE`, `ZREM`, `ZSCORE`, `ZCARD`, `ZADD` e `PEXPIREAT`. Defina nomes e caminhos no código ou em configuração confiável. Não aceite destinos enviados por clientes HTTP.

Para verificar expiração, renovação automática, remoção e isolamento entre prefixos em um Redis descartável, execute o teste de integração.

```sh
ARARA_REDIS_TEST_URL=redis://127.0.0.1:6379/0 \
  cargo test --locked -p arara --no-default-features --features discovery \
  --lib redis_live_discovery -- --ignored
```
