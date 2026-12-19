# WebSockets and Server-Sent Events

**English** · [Português (Brasil)](pt-BR/realtime.md) · [All guides](README.md)

The `realtime` feature adds an event hub to Arara. It is included in the `crud` feature and also works without a database. The local example lets you watch the same counter over both protocols and send text to an echo WebSocket.

```sh
cargo run --locked --no-default-features --features realtime --example realtime
```

Open [the demo](http://127.0.0.1:3106/) at this exact address. The server listens only on loopback. The [example source](../examples/realtime.rs) shows a read-only channel at `/relogio` and a bidirectional handler at `/eco`. In a second terminal, run `curl -N http://127.0.0.1:3106/relogio/events` to follow the SSE stream.

## Receive CRUD change notifications

The generated API publishes a notification when a record is created, updated, or deleted. Each resource has its own routes. To subscribe to `/produtos`, you need the `produtos:read` client role and, when tenant isolation is enabled, access to the selected tenant.

| Route | Purpose |
| --- | --- |
| `GET /produtos/events` | SSE with JSON data in `message` events |
| `GET /produtos/ws` | WebSocket with one JSON text message per change |
| `POST /produtos/stream-ticket` | Short-lived, single-use credential for browser connections |

An event identifies the action and resource, for example `{"event":"updated","resource":"produtos"}`. The possible actions are `created`, `updated`, and `deleted`. Rerun the authorized query when you receive an event. CRUD channels are read-only. Use POST, PUT, and DELETE on the API to modify records.

Clients that can set headers send the access token in `Authorization: Bearer …` and, when required, the tenant in `X-Tenant-ID`. With the token in `ACCESS_TOKEN`, this example follows events for the `acme` tenant. Omit the second header when using a single schema without multi-tenancy.

```sh
printf 'Authorization: Bearer %s\nX-Tenant-ID: acme\n' "$ACCESS_TOKEN" |
  curl -N --header @- http://127.0.0.1:3000/produtos/events
```

## Connect from a browser

Set `ARARA_STREAM_ORIGIN` to the exact origin of the page, such as `https://loja.example.org`. The setting rejects wildcards and trailing slashes. When a request includes `Origin`, the hub requires an exact match. If the variable is unset, the hub accepts only connections without `Origin`. Protected CRUD routes still require authorization. If the page runs on a different origin, also configure CORS on the server for the necessary HTTP requests.

Request a separate ticket for each browser connection. A ticket expires within 30 seconds and works once on the instance that issued it. Use HTTPS and WSS in production. Protect the query string in proxy logs, metrics, and traces. Never put the access token in a URL.

This example assumes the page and API share an origin. Pass the access token held by the application and the authorized tenant. The `onChange` function should fetch the latest data from the API.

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

To reconnect, obtain a new ticket and refresh the application state through the API. The example calls `close()` on SSE errors to prevent the browser from automatically retrying a URL whose ticket has already been used. An authenticated connection closes when the token used to open the subscription expires.

## Use the hub in custom routes

Create an application-wide hub with `EventHub::from_env()?` and mount `hub.router("pedidos")` under your chosen prefix. In the authorization middleware, insert `StreamScope::new(tenant_autorizado, Some(exp))` into the request extensions. Use the authorized tenant ID and an expiration time in Unix seconds. Requests with missing or expired scopes return 401. Use `None` only for sessions allowed to remain open indefinitely.

In your service, call `hub.publish(tenant_autorizado, "pedidos", json!({"event":"updated"}))` after committing the write. The return value is the local subscriber count at publication time. The application can also subscribe with `hub.subscribe(tenant_autorizado, "pedidos")` and use `recv().await` to consume serialized JSON on the server.

## Limits and operations

- Each tenant and topic pair buffers up to 64 events shared among local subscribers. Keep messages short. The hub releases the channel when the last subscriber leaves.
- If a subscriber misses more events than the buffer can hold, SSE sends `reset` and ends the stream. WebSocket connections close with code 1013. Sending text or binary data to a read-only channel closes the WebSocket with code 1008.
- SSE sends keepalive comments during idle periods. WebSockets send a ping every 20 seconds. Configure the proxy to accept upgrades, disable SSE buffering, and keep idle connections open for more than 20 seconds.
- Each process stores its own hub and tickets in memory. With multiple replicas, route ticket issuance and redemption to the same replica. Since v0.7, you can use the [distributed Event Bus](events.md) to relay notifications between hubs over Redis Pub/Sub. Without `ARARA_EVENT_BUS_URL`, notifications stay in the originating process.
- The hub provides no persistent replay. Query the current state when connecting, reconnecting, or detecting lag.

## Verify the setup

```sh
cargo test --locked --no-default-features --features realtime --test realtime
```

The [protocol tests](../tests/realtime.rs) cover stream expiration, origin checks, tenant isolation, lag, and a real WebSocket handshake. The [integration test](../tests/streams_e2e.py) requires Python with `aiohttp`, a generated application, migrated test schemas, and temporary tokens issued by Keycloak.
