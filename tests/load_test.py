"""Verifica a estatística, os limites e o alvo real do roteiro em docs/performance.md."""

import contextlib
import io
import json
from pathlib import Path
import sys
import unittest

import aiohttp

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "perf"))
import load


class Metrics(unittest.TestCase):
    def test_nearest_rank_and_success_rate(self):
        # Uma falha reduz a vazão útil e continua presente na distribuição.
        result = load.summarize(list(range(101, 0, -1)), {"timeout": 1}, 2_000_000_000)
        self.assertEqual(result["rps"], 50)
        self.assertEqual(result["p50_ns"], 51)
        self.assertEqual(result["p95_ns"], 96)
        self.assertEqual(result["p99_ns"], 100)

    def test_response_checks(self):
        uid = "0" * 32
        self.assertEqual(load.invalid(load.PING, 302, uid, b"ok"), "http_302")
        self.assertEqual(load.invalid(load.PING, 200, "", b"ok"), "request_id")
        self.assertEqual(load.invalid(load.PING, 200, uid, b"no"), "body")

    def test_rejects_unbounded_load(self):
        with contextlib.redirect_stderr(io.StringIO()):
            for args in (["--clients", "65"], ["--requests", "0"], ["--max-p95-ms", "nan"]):
                with self.assertRaises(SystemExit):
                    load.arguments(args)


class LocalServer(unittest.IsolatedAsyncioTestCase):
    async def test_dto_limit_and_healthy_responses(self):
        async with load.server() as (base, _), aiohttp.ClientSession(base_url=base) as session:
            async with session.post("/cotacao", json={"quantidade": 101}) as response:
                self.assertEqual(response.status, 422)
            result = await load.run_batch(session, 4, 100)
            self.assertEqual(result["requests"], 100)
            self.assertEqual(result["errors"], 0)

    async def test_unmet_threshold_fails_run(self):
        args = load.arguments(["--clients", "1", "--requests", "100", "--warmup", "64",
                               "--rounds", "1", "--min-rps", "1e20"])
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            code = await load.exercise(args)
        self.assertEqual(code, 1)
        self.assertFalse(json.loads(output.getvalue())["runs"][0]["accepted"])


if __name__ == "__main__":
    unittest.main()
