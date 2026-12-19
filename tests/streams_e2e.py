"""Canais protegidos. Exige aiohttp, dois schemas migrados e tokens do realm de teste."""
import asyncio
import json
import os
from pathlib import Path
import secrets
import sys

import aiohttp


if not __debug__ or os.getenv("ARARA_CLI_E2E") != "1" or len(sys.argv) != 2:
    sys.exit("Use ARARA_CLI_E2E=1 python3 tests/streams_e2e.py CAMINHO_DO_BINARIO")
binary = str(Path(sys.argv[1]).resolve(strict=True))
origin = "https://example.test"
writer = os.environ["E2E_WRITER_TOKEN"]
unprivileged = os.environ["E2E_NO_ROLE_TOKEN"]
config = {k: v for k, v in os.environ.items() if not k.startswith("E2E_")}
config.update(
    ARARA_BIND="127.0.0.1:0",
    ARARA_DEV_NO_AUTH="0",
    ARARA_TENANTS="acme:loja_a,bravo:loja_b",
    ARARA_REDIS_PREFIX="streams-" + secrets.token_hex(12),
    ARARA_STREAM_ORIGIN=origin,
)


def headers(tenant="acme", token=writer):
    return {"Authorization": "Bearer " + token, "X-Tenant-ID": tenant}


async def exercise(client):
    async def request(method, path, status, *, tenant="acme", token=writer, data=None):
        async with client.request(
            method, "/produtos" + path, headers=headers(tenant, token), json=data
        ) as response:
            assert response.status == status, (method, path, status, response.status)
            if status in (200, 201):
                return await response.json()

    async def ticket():
        payload = await request("POST", "/stream-ticket", 200)
        assert 0 < payload["expires_in"] <= 30
        return {"ticket": payload["ticket"]}

    async def create(tenant):
        dto = {"nome": "Teste de eventos", "preco": 890, "ativo": True}
        product = await request("POST", "", 201, tenant=tenant, data=dto)
        return "/" + str(product["id"])

    async def check_feeds(action):
        expected = {"resource": "produtos", "event": action}
        for ws in (websocket, direct_ws):
            assert await ws.receive_json(timeout=5) == expected
        for sse in (stream, direct_stream):
            line = await asyncio.wait_for(sse.content.readline(), 5)
            assert line.startswith(b"data: ") and json.loads(line[6:]) == expected
            assert (await asyncio.wait_for(sse.content.readline(), 5)).strip() == b""

    await request("POST", "/stream-ticket", 403, token=unprivileged)
    await request("GET", "/events", 403, token=unprivileged)
    bravo = await create("bravo")
    used = await ticket()
    for browser_orig in ("https://other.test", "null"):
        async with client.get("/produtos/events", headers=dict(headers(), Origin=browser_orig)) as res:
            assert res.status == 403

    async with (
        client.ws_connect("/produtos/ws", params=used, origin=origin) as websocket,
        client.ws_connect("/produtos/ws", headers=headers()) as direct_ws,
        client.get("/produtos/events", params=await ticket(), headers={"Origin": origin}) as stream,
        client.get("/produtos/events", headers=headers()) as direct_stream,
    ):
        for sse in (stream, direct_stream):
            assert sse.status == 200 and sse.content_type == "text/event-stream"
            assert (await asyncio.wait_for(sse.content.readline(), 5)).startswith(b":")
            assert (await asyncio.wait_for(sse.content.readline(), 5)).strip() == b""
        async with client.get("/produtos/events", params=used, headers={"Origin": origin}) as replay:
            assert replay.status == 401, replay.status
        # Se houver vazamento entre tenants, o primeiro evento de acme será deleted.
        await request("DELETE", bravo, 204, tenant="bravo")
        acme = await create("acme")
        await check_feeds("created")
        dto = {"nome": "Teste atualizado", "preco": 1190, "ativo": False}
        await request("PUT", acme, 200, data=dto)
        await check_feeds("updated")
        await request("DELETE", acme, 204)
        await check_feeds("deleted")
    print("WebSocket e SSE passaram com Bearer e tickets, origem, isolamento e 12 eventos.")


async def main():
    proc = await asyncio.create_subprocess_exec(
        binary, "serve", env=config, stdout=asyncio.subprocess.PIPE
    )
    try:
        output = (await asyncio.wait_for(proc.stdout.readline(), 30)).decode().strip()
        assert output.startswith("Swagger UI em http://127.0.0.1:"), output
        base = output.split()[-1].removesuffix("/docs")
        async with aiohttp.ClientSession(base_url=base) as client:
            await asyncio.wait_for(exercise(client), 35)
    finally:
        if proc.returncode is None:
            proc.terminate()
            await asyncio.wait_for(proc.wait(), 10)


asyncio.run(main())
