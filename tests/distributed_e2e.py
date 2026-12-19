"""Duas réplicas da API gerada no mesmo Redis e banco. Requer aiohttp e Keycloak."""
import asyncio
from contextlib import AsyncExitStack, asynccontextmanager
import json
import os
from pathlib import Path
import secrets
import sys

import aiohttp

if not __debug__ or os.getenv("ARARA_CLI_E2E") != "1" or len(sys.argv) != 2:
    sys.exit("Use ARARA_CLI_E2E=1 python3 tests/distributed_e2e.py CAMINHO_DO_BINARIO")

binary = str(Path(sys.argv[1]).resolve(strict=True))
writer = os.environ["E2E_WRITER_TOKEN"]
config = {key: value for key, value in os.environ.items() if not key.startswith("E2E_")}
prefix = "e2e-" + secrets.token_hex(12)
config.update(
    ARARA_BIND="127.0.0.1:0",
    ARARA_DEV_NO_AUTH="0",
    ARARA_TENANTS="acme:loja_a,bravo:loja_b",
    ARARA_REDIS_PREFIX=prefix,
    ARARA_EVENT_BUS_PREFIX=prefix,
    ARARA_EVENT_BUS_URL=config.get("ARARA_EVENT_BUS_URL") or config["ARARA_REDIS_URL"],
)


def headers(tenant):
    return {"Authorization": "Bearer " + writer, "X-Tenant-ID": tenant}


@asynccontextmanager
async def replica():
    proc = await asyncio.create_subprocess_exec(
        binary, "serve", env=config, stdout=asyncio.subprocess.PIPE
    )
    try:
        output = (await asyncio.wait_for(proc.stdout.readline(), 30)).decode().strip()
        assert output.startswith("Swagger UI em http://127.0.0.1:"), output
        base = output.split()[-1].removesuffix("/docs")
        async with aiohttp.ClientSession(base_url=base) as client:
            yield client
    finally:
        if proc.returncode is None:
            proc.terminate()
            await asyncio.wait_for(proc.wait(), 10)


async def write(client, tenant, method, path=""):
    dto = {"nome": "Evento distribuído", "preco": 123, "ativo": True}
    async with client.request(
        method, "/produtos" + path, headers=headers(tenant),
        json=None if method == "DELETE" else dto,
    ) as response:
        expected = {"POST": 201, "PUT": 200, "DELETE": 204}[method]
        assert response.status == expected, (tenant, method, response.status)
        if method == "POST":
            return "/" + str((await response.json())["id"])


async def exercise(first, second):
    async with AsyncExitStack() as stack:
        streams = {"acme": [], "bravo": []}
        for tenant, feeds in streams.items():
            for client in (first, second):
                stream = await stack.enter_async_context(
                    client.get("/produtos/events", headers=headers(tenant))
                )
                assert stream.status == 200 and stream.content_type == "text/event-stream"
                assert (await stream.content.readline()).startswith(b":")
                assert (await stream.content.readline()).strip() == b""
                feeds.append(stream.content)

        async def check(tenant, event):
            for feed in streams[tenant]:
                line = await asyncio.wait_for(feed.readline(), 5)
                assert line.startswith(b"data: "), line
                assert json.loads(line[6:]) == {"resource": "produtos", "event": event}
                assert (await feed.readline()).strip() == b""

        # Alternar a origem detecta falhas em cada direção e ecos duplicados.
        acme = await write(first, "acme", "POST")
        await check("acme", "created")
        await write(second, "acme", "PUT", acme)
        await check("acme", "updated")
        bravo = await write(second, "bravo", "POST")
        await check("bravo", "created")
        await write(first, "bravo", "DELETE", bravo)
        await check("bravo", "deleted")
        await write(second, "acme", "DELETE", acme)
        await check("acme", "deleted")

        # Nenhuma mensagem pendente em nenhum tenant ou réplica.
        async def idle(feed):
            try:
                extra = await asyncio.wait_for(feed.readline(), 0.4)
            except asyncio.TimeoutError:
                return
            raise AssertionError(f"Evento duplicado ou indevido: {extra!r}")

        await asyncio.gather(*(idle(feed) for feeds in streams.values() for feed in feeds))


async def main():
    async with replica() as first, replica() as second:
        await asyncio.wait_for(exercise(first, second), 35)
    print("Pub/Sub passou com duas réplicas, dois tenants e dez entregas SSE sem duplicação.")


asyncio.run(main())
