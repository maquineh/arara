# WebSocket e Server-Sent Events

[English](../realtime.md) · **Português (Brasil)** · [Todos os guias](README.md)

A feature `realtime` adiciona um hub de eventos ao Arara. Ela faz parte da feature `crud` e também funciona sem banco de dados. O exemplo local permite acompanhar o mesmo contador pelos dois protocolos e enviar texto a um WebSocket de eco.

```sh
cargo run --locked --no-default-features --features realtime --example realtime
```

Abra [a demonstração](http://127.0.0.1:3106/) nesse endereço exato. O servidor escuta somente em loopback. O [código do exemplo](../../examples/realtime.rs) mostra um canal de leitura em `/relogio` e um handler bidirecional em `/eco`. Em outro terminal, `curl -N http://127.0.0.1:3106/relogio/events` acompanha o SSE.

## Receber mudanças de um CRUD

A API gerada publica uma notificação de criação, alteração ou exclusão. Cada recurso tem as próprias rotas. Para `/produtos`, o leitor precisa do papel de cliente `produtos:read` e, quando o isolamento por tenant está ativo, do acesso ao tenant selecionado.

| Rota | Uso |
| --- | --- |
| `GET /produtos/events` | SSE com dados JSON em `message` |
| `GET /produtos/ws` | WebSocket com uma mensagem de texto JSON por mudança |
| `POST /produtos/stream-ticket` | Credencial curta de uso único para conectar pelo navegador |

O evento indica a ação e o recurso. Por exemplo, `{"event":"updated","resource":"produtos"}`. As ações possíveis são `created`, `updated` e `deleted`. Releia a consulta autorizada ao receber o evento. Os canais do CRUD são de leitura. Use POST, PUT e DELETE na API para modificar os registros.

Clientes capazes de definir cabeçalhos enviam o access token em `Authorization: Bearer …` e, quando necessário, o tenant em `X-Tenant-ID`. Com o token na variável `ACCESS_TOKEN`, o exemplo acompanha o tenant `acme`. Omita o segundo cabeçalho ao usar apenas um esquema sem multi-tenancy.

```sh
printf 'Authorization: Bearer %s\nX-Tenant-ID: acme\n' "$ACCESS_TOKEN" |
  curl -N --header @- http://127.0.0.1:3000/produtos/events
```

## Conectar pelo navegador

Defina `ARARA_STREAM_ORIGIN` com a origem exata da página, por exemplo `https://loja.example.org`. A configuração rejeita curingas e barras finais. Quando `Origin` está presente, o hub exige correspondência. Quando a variável está ausente, o hub aceita apenas conexões sem `Origin`. A autorização continua obrigatória no CRUD protegido. Para uma página de outra origem, configure também CORS no servidor para as chamadas HTTP necessárias.

No navegador, solicite um ticket por conexão. Ele expira em até 30 segundos e funciona uma única vez na instância que o emitiu. Use HTTPS e WSS em produção. Proteja a query string nos logs do proxy, nas métricas e no rastreamento. Não inclua o access token na URL.

O exemplo abaixo usa uma página servida na mesma origem da API. Passe o access token mantido pela aplicação e o tenant autorizado. A função `onChange` deve buscar novamente os dados da API.

```js
async function openProducts(accessToken, tenant, protocol, onChange) {
  const headers = { Authorization: "Bearer " + accessToken };
  if (tenant) headers["X-Tenant-ID"] = tenant;
  const response = await fetch("/produtos/stream-ticket", {
    method: "POST", headers, cache: "no-store"
  });
  if (!response.ok) throw new Error("Falha ao abrir canal " + response.status);
  const { ticket } = await response.json();
  const url = new URL(protocol === "ws" ? "/produtos/ws" : "/produtos/events", location.href);
  url.searchParams.set("ticket", ticket);
  if (protocol === "ws") {
    url.protocol = location.protocol === "https:" ? "wss:" : "ws:";
    const ws = new WebSocket(url);
    ws.onmessage = event => onChange(JSON.parse(event.data));
    return ws;
  }
  const sse = new EventSource(url);
  sse.onmessage = event => onChange(JSON.parse(event.data));
  sse.addEventListener("reset", () => {
    sse.close();
    onChange({event: "reset", resource: "produtos"});
  });
  sse.onerror = () => sse.close();
  return sse;
}
```

Para reconectar, obtenha um novo ticket e atualize o estado pela API. O código chama `close()` em caso de erro para impedir que o navegador repita automaticamente uma URL já consumida. A conexão autenticada se encerra quando o token que originou a assinatura expira.

## Usar o hub em rotas próprias

Crie um `EventHub::from_env()?` compartilhado pela aplicação e monte `hub.router("pedidos")` sob o prefixo desejado. No middleware de autorização, insira `StreamScope::new(tenant_autorizado, Some(exp))` nas extensões da requisição, usando o identificador já autorizado e o instante de expiração em segundos Unix. Uma requisição sem escopo ou com escopo vencido recebe 401. Use `None` apenas quando a sessão puder permanecer aberta sem expiração.

No serviço, chame `hub.publish(tenant_autorizado, "pedidos", json!({"event":"updated"}))` após confirmar a gravação. O número devolvido indica assinantes locais no momento da publicação. A aplicação também pode assinar `hub.subscribe(tenant_autorizado, "pedidos")` e usar `recv().await` para consumir o JSON serializado no servidor.

## Limites e operação

- Cada par de tenant e tópico mantém até 64 eventos, compartilhados pelos assinantes locais. Publique mensagens curtas. O hub libera a sala quando o último assinante sai.
- Quando um assinante acumula atraso acima da capacidade, o SSE envia `reset` e encerra. O WebSocket fecha com código 1013. O envio de texto ou binário pelo cliente ao canal de leitura fecha o WebSocket com código 1008.
- O SSE envia comentários de manutenção durante a inatividade. O WebSocket envia ping a cada 20 segundos. Configure o proxy para aceitar upgrades, desativar buffering de SSE e manter conexões ociosas por mais de 20 segundos.
- O hub e os tickets residem na memória de cada processo. Com várias réplicas, direcione a emissão e o consumo do ticket à mesma réplica. A partir da v0.7, configure o [Event Bus distribuído](events.md) para transmitir notificações entre os hubs via Redis Pub/Sub. Sem `ARARA_EVENT_BUS_URL`, as notificações ficam no processo de origem.
- Não há replay persistente. A aplicação deve consultar o estado atual ao conectar, reconectar ou detectar atraso.

## Verificar

```sh
cargo test --locked --no-default-features --features realtime --test realtime
```

Os [testes de protocolo](../../tests/realtime.rs) cobrem expiração de streams, autorização de origem, isolamento, atraso e um handshake WebSocket real. O [teste de integração](../../tests/streams_e2e.py) requer Python com `aiohttp`, o aplicativo gerado, os schemas de teste já migrados e tokens temporários emitidos pelo Keycloak.
