"""Testes do gerador de carga integrada sem serviços externos."""

import io
import json
import os
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import stack_load
import stack


class Validation(unittest.TestCase):
    row = {"id": 12, "nome": "Açaí", "preco": 499, "ativo": True}

    def test_cache_cannot_mask_stale_data(self):
        response = SimpleNamespace(status=200, content_type="application/json",
                                   headers={"X-Arara-Cache": "HIT"})
        valid = json.dumps(self.row).encode()
        stale = json.dumps(dict(self.row, preco=498)).encode()
        self.assertIsNone(stack.check("HIT", response, valid, self.row))
        self.assertEqual(stack.check("HIT", response, stale, self.row), "content")
        self.assertEqual(stack.check("MISS", response, valid, self.row), "cache")
        response.headers["X-Arara-Cache"] = "BYPASS"
        self.assertEqual(stack.check("MISS", response, valid, self.row), "cache")
        response.status = 429
        self.assertEqual(stack.check("put", response, valid, self.row), "http_429")

    def test_graphql_errors_are_failures_even_on_http_success(self):
        response = SimpleNamespace(status=200, content_type="application/json",
                                   headers={"Cache-Control": "no-store"})
        data = {"data": {"produtosById": dict(self.row, id="12", preco="499")}}
        self.assertIsNone(stack.check("graphql", response, json.dumps(data), self.row))
        data["errors"] = [{"message": "erro"}]
        self.assertEqual(stack.check("graphql", response, json.dumps(data), self.row), "content")
        self.assertEqual(stack.check("graphql", response, b"{", self.row), "json")

    def test_refuses_external_services_and_alternative_hosts(self):
        for value in ("redis://example.org:6379", "redis://127.0.0.1:6379?host=example.org",
                      "redis://127.0.0.1:6379@example.org:6379"):
            with patch.dict(os.environ, ENDPOINT=value), self.assertRaises(ValueError):
                stack_load.local_url("ENDPOINT", "redis")

    @patch.multiple(stack_load, LEVELS=(1,), WARMUP=0, ROUNDS=0)
    def test_audit_requires_correlation_even_with_correct_counts(self):
        def records():
            events = [{"request_id": str(i), "event": "arara.http.access", "method": method,
                       "actor_id": "actor", "status": status, "outcome": outcome}
                      for i, (method, status, outcome) in enumerate((
                          ("GET", 200, "success"), ("GET", 401, "denied"), ("POST", 201, "success")))]
            return io.StringIO("\n".join(json.dumps(event) for event in events))

        for key, expected in (("2", True), ("0", False)):
            with patch.object(stack_load, "psql", side_effect=[f"{key}|POST|actor", "1"]):
                self.assertEqual(stack_load.audit({}, "temp", records())["matched"], expected)


if __name__ == "__main__":
    unittest.main()
