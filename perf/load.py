"""Carga HTTP fechada contra o processo local examples/load_target.rs."""

import argparse
import asyncio
from collections import Counter
from contextlib import asynccontextmanager
from dataclasses import dataclass
import json
import math
import os
from pathlib import Path
import platform
import re
import sys
from time import perf_counter_ns

import aiohttp


@dataclass(frozen=True)
class Request:
    method: str
    path: str
    expected: bytes
    body: bytes | None = None


PING = Request("GET", "/ping", b"ok")
ITEM = Request("GET", "/produtos/42", b'{"id":42,"preco_centavos":250}')
QUOTE = Request("POST", "/cotacao", b'{"total_centavos":750}', b'{"quantidade":3}')
MIX = (PING, ITEM, QUOTE, ITEM)


@asynccontextmanager
async def server():
    root = Path(__file__).resolve().parent.parent
    target = Path(os.environ.get("CARGO_TARGET_DIR", root / "target"))
    name = "load_target.exe" if os.name == "nt" else "load_target"
    executable = (target / "release" / "examples" / name).resolve(strict=True)
    child = await asyncio.create_subprocess_exec(executable, stdout=asyncio.subprocess.PIPE)
    try:
        line = await asyncio.wait_for(child.stdout.readline(), timeout=5)
        version, value = line.decode("ascii").split()
        port = int(value)
        if not 1 <= port <= 65535:
            raise RuntimeError("Porta de teste inválida")
        yield f"http://127.0.0.1:{port}", version
    finally:
        if child.returncode is None:
            child.terminate()
            try:
                await asyncio.wait_for(child.wait(), timeout=3)
            except asyncio.TimeoutError:
                child.kill()
                await child.wait()


def invalid(case, status, request_id, body):
    if status != 200:
        return f"http_{status}"
    if not re.fullmatch("[0-9a-f]{32}", request_id):
        return "request_id"
    if case.expected != body:
        return "body"
    return None


def summarize(latencies, errors, elapsed):
    latencies.sort()
    count = len(latencies)
    failures = sum(errors.values())
    result = {
        "requests": count,
        "elapsed_ns": elapsed,
        "errors": failures,
        "categories": dict(errors),
        "rps": round((count - failures) * 1e9 / elapsed, 2),
    }
    for percentile in (50, 95, 99):
        index = (count * percentile + 99) // 100 - 1
        result[f"p{percentile}_ns"] = latencies[index]
    return result


async def run_batch(session, concurrency, total):
    samples = []
    errors = Counter()
    queue = iter(range(total))

    async def client():
        for seq in queue:
            case = MIX[seq % len(MIX)]
            headers = {"Content-Type": "application/json"} if case.body is not None else {}
            start = perf_counter_ns()
            try:
                async with session.request(
                    case.method, case.path, data=case.body, headers=headers, allow_redirects=False
                ) as response:
                    body = await response.read()
                elapsed = perf_counter_ns() - start
                problem = invalid(case, response.status, response.headers.get("X-Request-ID", ""), body)
            except asyncio.TimeoutError:
                elapsed, problem = perf_counter_ns() - start, "timeout"
            except aiohttp.ClientError:
                elapsed, problem = perf_counter_ns() - start, "transport"
            samples.append(elapsed)
            if problem:
                errors[problem] += 1

    start = perf_counter_ns()
    await asyncio.gather(*(client() for _ in range(concurrency)))
    return summarize(samples, errors, perf_counter_ns() - start)


async def exercise(args):
    runs = []
    failed = False
    async with server() as (base, version):
        for clients in args.clients:
            async with aiohttp.ClientSession(
                base_url=base,
                connector=aiohttp.TCPConnector(limit=clients),
                trust_env=False,
                headers={"Accept-Encoding": "identity"},
                timeout=aiohttp.ClientTimeout(total=2),
            ) as session:
                warmup = await run_batch(session, clients, args.warmup)
                if warmup["errors"]:
                    raise RuntimeError(f"Erros no aquecimento {warmup['categories']}")
                for iteration in range(1, args.rounds + 1):
                    row = await run_batch(session, clients, args.requests)
                    row.update(clients=clients, iteration=iteration)
                    row["accepted"] = (
                        row["errors"] == 0
                        and row["p95_ns"] <= args.max_p95_ms * 1e6
                        and row["rps"] >= args.min_rps
                    )
                    failed |= not row["accepted"]
                    runs.append(row)
    result = {
        "version": version,
        "python": platform.python_version(),
        "aiohttp": aiohttp.__version__,
        "system": platform.system(),
        "kernel": platform.release(),
        "cpu_count": os.cpu_count(),
        "warmup_per_level": args.warmup,
        "max_p95_ms": args.max_p95_ms,
        "min_rps": args.min_rps,
        "runs": runs,
    }
    print(json.dumps(result, indent=2))
    return int(failed)


def arguments(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--clients", type=int, nargs="+", default=[1, 8, 32])
    parser.add_argument("--requests", type=int, default=10000, help="requisições por rodada")
    parser.add_argument("--warmup", type=int, default=1000, help="aquecimento por nível de concorrência")
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--max-p95-ms", type=float, default=2000)
    parser.add_argument("--min-rps", type=float, default=0)
    args = parser.parse_args(argv)
    if len(args.clients) > 8 or not all(1 <= count <= 64 for count in args.clients):
        parser.error("escolha até oito níveis com 1 a 64 clientes cada")
    if not 100 <= args.requests <= 100000 or not 64 <= args.warmup <= 10000:
        parser.error("use 100 a 100000 requisições e 64 a 10000 de aquecimento")
    if not 1 <= args.rounds <= 10 or args.rounds * args.requests * len(args.clients) > 500000:
        parser.error("use 1 a 10 rodadas e no máximo 500000 requisições medidas")
    if not (0 < args.max_p95_ms <= 2000 and 0 <= args.min_rps < math.inf):
        parser.error("use 0 < max-p95-ms <= 2000 e min-rps finito e não negativo")
    return args


if __name__ == "__main__":
    params = arguments(sys.argv[1:])
    sys.exit(asyncio.run(asyncio.wait_for(exercise(params), timeout=120)))
