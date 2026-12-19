# API Gateway

[English](../gateway.md) · **Português (Brasil)** · [Todos os guias](README.md)

O gateway recebe requisições HTTP em prefixos declarados sob `/gateway/`. Cada regra escolhe um serviço do [catálogo de descoberta](discovery.md), os métodos permitidos e a autorização. A chamada usa o mesmo circuito por serviço que `Discovery::get`. O [Arara Admin](admin.md) lê os contadores por regra.

## Testar em loopback

Na raiz do framework, execute o [exemplo](../../examples/gateway.rs). O processo cria um catálogo em uma porta local livre e abre o gateway na porta 3108.

```sh
cargo run --locked --no-default-features --features gateway --example gateway
```

Em outro terminal, consulte a coleção, o detalhe e o método recusado.

```sh
curl -i http://127.0.0.1:3108/gateway/itens
curl -i http://127.0.0.1:3108/gateway/itens/42
curl -i -X DELETE http://127.0.0.1:3108/gateway/itens/42
```

As duas primeiras chamadas retornam 200. O DELETE retorna 405 e informa `Allow: GET`, sem chegar ao catálogo.

## Rotas protegidas

Em uma aplicação com `platform`, configure o [Keycloak](keycloak.md) e os serviços antes de iniciar `serve`. Este exemplo separa a leitura da gravação. Aponte o catálogo para uma API confiável que aceite a audiência do token.

```sh
export ARARA_SERVICES='estoque=https://estoque.example.org,estoque=https://estoque-b.example.org'
export ARARA_GATEWAY_ROUTES='[
  {"prefix":"/gateway/consulta","service":"estoque","upstream_path":"/produtos",
   "methods":["GET","HEAD"],"role":"produtos:read","forward_bearer":true,"tenant":true},
  {"prefix":"/gateway/edicao","service":"estoque","upstream_path":"/produtos",
   "methods":["POST","PUT"],"role":"produtos:write","forward_bearer":true,"tenant":true}
]'
cargo run -- serve
```

`GET /gateway/consulta/7?idioma=pt` chega ao destino como `GET /produtos/7?idioma=pt`. Para esse exemplo, envie um token com os papéis de cliente `produtos:read` e `tenant:acme` e o cabeçalho `X-Tenant-ID: acme`. O serviço de destino também deve validar o token e autorizar o acesso ao registro. A descoberta dinâmica aceita `ARARA_DISCOVERY_URL` e `ARARA_DISCOVERY_PREFIX` no lugar da lista estática ou em conjunto com ela.

A ausência de `ARARA_GATEWAY_ROUTES` mantém o gateway desativado. A variável deve conter um array JSON de 1 a 128 regras, com até 64 KiB. A inicialização recusa campos desconhecidos, prefixos sobrepostos, métodos duplicados, ausência de descoberta e rotas protegidas sem Keycloak.

| Campo | Uso |
| --- | --- |
| `prefix` | Caminho literal sob `/gateway/`, sem barra final. A regra cobre o prefixo e os seus descendentes |
| `service` | Nome lógico do serviço. A origem vem do registro confiável |
| `upstream_path` | Base do caminho de destino. Se omitida, a regra cobre a raiz do serviço. Prefira uma subárvore específica |
| `methods` | Lista obrigatória entre `GET`, `HEAD`, `POST`, `PUT`, `PATCH` e `DELETE`. Declare `HEAD` separadamente |
| `flag` | Nome opcional de uma [feature flag](policies.md). A regra é avaliada após autenticação e autorização |
| `role` | Papel de cliente literal do Keycloak. Obrigatório em rota protegida |
| `public` | Use `true` apenas para expor uma rota sem autenticação. Incompatível com `role`, `tenant` e `forward_bearer` |
| `forward_bearer` | Se `true`, envia o Bearer já verificado ao serviço. Desativado por padrão |
| `tenant` | Se `true`, exige um único `X-Tenant-ID` válido e o papel `tenant:<id>`. Encaminha o identificador somente após a autorização |

Em um servidor próprio, habilite a feature `gateway`. O código abaixo constrói as rotas sem iniciar o CRUD.

```rust
use arara::{App, discovery::Discovery, gateway::Gateway, keycloak::Keycloak};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let auth = Keycloak::from_env()?;
    let discovery = Discovery::from_env()?;
    let gateway = Gateway::from_env(Some(auth), discovery)?
        .ok_or("defina ARARA_GATEWAY_ROUTES")?;
    App::new().merge(gateway.router()).run("127.0.0.1:3000").await?;
    Ok(())
}
```

Use `Gateway::from_json` para fornecer as regras no programa. Reserve os prefixos para o gateway ao mesclar outras rotas. A definição de uma rota de proxy não protege os endpoints locais do próprio processo. Restrinja o acesso direto aos serviços de destino e o acesso de escrita ao registro, sobretudo se encaminhar Bearer.

## Limites e tratamento das respostas

- O gateway trata APIs HTTP com corpo limitado. Há um limite de 2 MiB por corpo em cada direção e um prazo de dez segundos para receber a entrada. A aplicação pode impor limites menores. Para gRPC, WebSocket e SSE use os servidores ou handlers próprios.
- O caminho e a query recebidos somam até 8.192 bytes. Os segmentos do caminho aceitam letras e números ASCII, ponto, hífen, sublinhado e til. Segmentos `.` e `..`, barras duplas e escapes percentuais no caminho são recusados. Parâmetros de consulta aceitam percent-encoding. Evite transportar segredos pela URL.
- Os caminhos de destino que começam com os segmentos `admin`, `metrics` e `gateway` são reservados. Redirecionamentos não são seguidos. O cliente HTTP interno desativa o proxy do ambiente e a repetição automática do transporte. Para habilitar novas tentativas de GET e HEAD por serviço, configure [ARARA_RESILIENCE](policies.md). Configure origens HTTPS ou HTTP em loopback.
- O destino pode receber `Accept`, `Accept-Language`, `Content-Type`, condicionais HTTP e `Idempotency-Key`. O gateway descarta cookies, campos de encaminhamento e identidade informados pelo cliente e opções indicadas por `Connection`. Um `traceparent` pode ser gerado a partir do [contexto ativo](observability.md). Cabeçalhos de autenticação e tenant seguem apenas as opções da regra.
- As respostas incluem `Cache-Control: no-store`. O gateway preserva o tipo de conteúdo, validadores, `Allow`, `Retry-After` e os três cabeçalhos de cota do Arara quando aplicáveis. Não repassa cookies, política CORS nem `Location`. O cliente deve obter o ID criado no corpo da resposta.
- Respostas 4xx do destino preservam o corpo. Uma resposta 5xx conta como falha do serviço e volta com o mesmo status, sem o corpo interno. A ausência de instância, uma falha de descoberta ou um circuito aberto resulta em 503. Falha de transporte, corpo de resposta excessivo, conteúdo codificado ou redirecionamento produz 502. O prazo do circuito produz 504. Um timeout pode ocorrer depois de uma alteração no destino. Verifique a operação ou use idempotência antes de repetir uma escrita.
- `snapshot()` expõe prefixo, serviço, proteção e totais locais de entradas, erros 5xx e recusas 401/403. Os totais incluem recusas antes da chamada e respostas do serviço. O painel não expõe origem, tokens ou nomes dos papéis.

## Validação

```sh
cargo test --locked -p arara --no-default-features --features gateway --test gateway
```

O [teste Rust](../../tests/gateway.rs) abre servidores de loopback e verifica seleção de destinos, métodos, cabeçalhos, limites, circuitos e tratamento das respostas. O [teste de integração](../../tests/gateway_e2e.py) usa em conjunto duas instâncias da aplicação gerada, uma com gateway, e o [realm descartável do roteiro da API](testes-api.md). Ele confere os papéis, a retenção e o repasse de Bearer, o CRUD e os contadores do painel.
