"""Carga fechada sobre o processo iniciado por tests/stack_load.py."""

import asyncio
from collections import Counter
import json
import os
import platform
from time import perf_counter_ns

import aiohttp

from load import summarize

LEVELS = (1, 8, 16)
ROUNDS = 3
WARMUP = 64
CYCLES = 512
MAX_P95_MS = 2000
QUERY = "query Item($id:ID!){produtosById(id:$id){id nome ativo preco}}"


def check(case, response, raw, row):
    if response.status != 200:
        return f"http_{response.status}"
    if case in ("HIT", "MISS") and response.headers.get("X-Arara-Cache") != case:
        return "cache"
    if response.content_type != "application/json":
        return "content_type"
    try:
        body = json.loads(raw)
    except ValueError:
        return "json"
    expected = row
    if case == "graphql":
        if response.headers.get("Cache-Control") != "no-store":
            return "cache_control"
        expected = {"data": {"produtosById": dict(row, id=str(row["id"]), preco=str(row["preco"]))}}
    if body != expected:
        return "content"
    return None


async def request(session, case, row, samples, errors, reader, writer):
    path = f'/produtos/{row["id"]}'
    method, headers, body = "GET", reader, None
    if case == "put":
        method, headers = "PUT", writer
        body = {k: v for k, v in row.items() if k != "id"}
    elif case == "graphql":
        method, path = "POST", "/graphql"
        body = {"query": QUERY, "variables": {"id": str(row["id"])}}
    start = perf_counter_ns()
    try:
        async with session.request(method, path, headers=headers, json=body,
                                   allow_redirects=False) as response:
            raw = await response.read()
            elapsed = perf_counter_ns() - start
            problem = check(case, response, raw, row)
    except asyncio.TimeoutError:
        elapsed, problem = perf_counter_ns() - start, "timeout"
    except aiohttp.ClientError:
        elapsed, problem = perf_counter_ns() - start, "transport"
    samples.append((case, elapsed))
    if problem:
        errors[f"{case}.{problem}"] += 1


async def batch(session, rows, cycles, reader, writer):
    samples = []
    errors = Counter()

    async def write(row):
        row["preco"] += 1
        await request(session, "put", row, samples, errors, reader, writer)

    async def read(row):
        for case in ("MISS", "graphql", "HIT"):
            await request(session, case, row, samples, errors, reader, writer)

    # Uma gravação invalida o recurso inteiro, inclusive para outros IDs.
    # A barreira evita que uma gravação concorrente cause BYPASS durante o GET.
    start = perf_counter_ns()
    for _ in range(cycles // len(rows)):
        await asyncio.gather(*(write(row) for row in rows))
        await asyncio.gather(*(read(row) for row in rows))
    duration = perf_counter_ns() - start
    result = summarize([elapsed for _, elapsed in samples], errors, duration)
    result["accepted"] = not errors and result["p95_ns"] <= MAX_P95_MS * 1_000_000
    return result, samples


async def exercise(port):
    def headers(role):
        return {"X-Tenant-ID": "acme", "Authorization": "Bearer " + os.environ[f"E2E_{role}_TOKEN"]}

    reader, writer = headers("READER"), headers("WRITER")
    report = {
        "python": platform.python_version(), "aiohttp": aiohttp.__version__,
        "cpu_count": os.cpu_count(), "system": platform.system(),
        "warmup_requests_per_level": 4 * WARMUP, "max_p95_ms": MAX_P95_MS,
        "runs": [], "by_operation": [],
    }
    async with aiohttp.ClientSession(
        base_url=f"http://127.0.0.1:{port}", trust_env=False,
        connector=aiohttp.TCPConnector(limit=max(LEVELS)),
        timeout=aiohttp.ClientTimeout(total=3),
    ) as session:
        async with session.get("/openapi.json", allow_redirects=False) as response:
            spec = await response.json()
            if not {"/produtos", "/clientes", "/categorias"} <= spec["paths"].keys():
                raise RuntimeError("Gere loja com os três recursos do roteiro")
            report["version"] = spec["info"]["version"]
        async with session.get("/produtos", headers={"X-Tenant-ID": "acme"},
                               allow_redirects=False) as response:
            if response.status != 401:
                raise RuntimeError("A API não exigiu autenticação")
        rows = []
        for i in range(max(LEVELS)):
            dto = {"nome": f"Açaí {i}", "preco": i, "ativo": i % 2 == 0}
            async with session.post("/produtos", json=dto, headers=writer,
                                    allow_redirects=False) as response:
                row = await response.json()
                if response.status != 201 or row != dict(dto, id=row["id"]):
                    raise RuntimeError("Falha na criação de produto")
                rows.append(row)
        if len({r["id"] for r in rows}) != len(rows):
            raise RuntimeError("IDs repetidos")
        for clients in LEVELS:
            cohort = rows[:clients]
            warmup, _ = await batch(session, cohort, WARMUP, reader, writer)
            if warmup["errors"]:
                raise RuntimeError(f'Falhas no aquecimento com {clients} clientes {warmup["categories"]}')
            elapsed_total = 0
            groups = {key: [] for key in ("put", "MISS", "graphql", "HIT")}
            for number in range(1, ROUNDS + 1):
                result, samples = await batch(session, cohort, CYCLES, reader, writer)
                elapsed_total += result["elapsed_ns"]
                report["runs"].append(dict(result, clients=clients, iteration=number))
                for case, elapsed in samples:
                    groups[case].append(elapsed)
            for case, values in groups.items():
                # Não há janela de tempo exclusiva de cada operação no lote misto.
                distribution = summarize(values, Counter(), elapsed_total)
                report["by_operation"].append({
                    "clients": clients, "case": case,
                    **{k: distribution[k] for k in ("requests", "p50_ns", "p95_ns", "p99_ns")},
                })
    return report, rows
