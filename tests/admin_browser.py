"""Verificação opcional de Operações com a API gerada e um realm descartável."""
import json
import os
from pathlib import Path
import socket
import subprocess

import grpc
from playwright.sync_api import sync_playwright


def exercise(server, config, http, sql, wait_state):
    saga_example = Path(os.environ["ARARA_SAGA_EXAMPLE"]).resolve(strict=True)
    for scenario in ["concluir", "recusar", "pendente"]:
        subprocess.run([saga_example, scenario], env=config, check=True, timeout=10, capture_output=True)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        address = "127.0.0.1:" + str(sock.getsockname()[1])
    rules = [
        dict(prefix="/gateway/produtos", service="catalogo", methods=["GET"], role="produtos:read",
             forward_bearer=True, tenant=True, upstream_path="/produtos"),
        dict(prefix="/gateway/estoque", service="catalogo", methods=["POST"], role="produtos:write",
             forward_bearer=True, tenant=True, upstream_path="/produtos"),
    ]
    with server(ARARA_OUTBOX="0") as upstream, server(
        ARARA_SERVICES="catalogo=" + upstream, ARARA_GATEWAY_ROUTES=json.dumps(rules),
        ARARA_GRPC_BIND=address
    ) as base:
        # A saída de cada operação local tem uma confirmação do broker.
        dto = dict(nome="Teste de entrega", preco=150, ativo=True)
        for _ in range(12):
            http(base, "/produtos", 201, "WRITER", "POST", dto)
        for _ in range(26):
            http(base, "/gateway/produtos", 200, "READER")
        for _ in range(4):
            http(base, "/gateway/estoque", 403, "READER", "POST", dto)
        with grpc.insecure_channel(address) as channel:
            rpc = channel.unary_unary("/arara.v1.Runtime/GetInfo")
            for _ in range(18):
                assert b"loja" in rpc(b"", timeout=3, metadata=[
                    ("authorization", "Bearer " + config["ARARA_GRPC_TOKEN"])
                ])
        wait_state(2, 15)
        sql("UPDATE @schema.arara_outbox SET state_code=3,attempts=12 WHERE envelope->'data'->>'event'='deleted'")
        check_page(base, wait_state)


def check_page(base, wait_state):
    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=os.getenv("CHROMIUM_BIN"), headless=True,
                                    args=["--disable-dev-shm-usage", "--disable-gpu"])
        page = browser.new_page(viewport={"width": 1420, "height": 1120}, locale="pt-BR")
        page.set_default_timeout(8000)
        errors, urls = [], []
        page.on("pageerror", lambda error: errors.append(str(error)))
        page.on("request", lambda req: urls.append(req.url))
        page.goto(base + "/admin#operacoes")

        def signin(account):
            page.fill("#secret", os.environ["E2E_" + account + "_TOKEN"])
            page.click("#signin button")
            page.wait_for_selector("#operations:visible")
            page.wait_for_selector("#sagaList tbody tr")

        signin("OBSERVER")
        assert not page.is_visible("#retryDead")
        page.click("#logout")
        signin("RECOVERY")
        page.click("#auto")
        assert "18" in page.inner_text("#opMetrics")
        assert "1 exige atenção" in page.inner_text("#opMetrics")
        assert page.locator("#gateways tbody tr").count() == 2
        assert page.locator("#sagaList tbody tr").count() == 3
        page.select_option("#sagaFilter", "pending")
        assert page.locator("#sagaList tbody tr").count() == 1
        page.select_option("#sagaFilter", "all")
        for width in (390, 760, 1024, 1420):
            page.set_viewport_size(dict(width=width, height=1120))
            assert page.evaluate("document.documentElement.scrollWidth<=window.innerWidth"), width
        page.click("#retryDead")
        page.click("#cancelRetry")
        assert page.is_visible("#retryDead")
        page.click("#retryDead")
        page.click("#confirmRetry")
        page.wait_for_selector("#retryRow", state="hidden")
        wait_state(2, 15)
        page.click("#refresh")
        page.wait_for_selector("#deliveryState .badge:not(.warn):not(.bad)")
        page.mouse.move(0, 0)
        page.click("#auto")
        page.mouse.move(0, 0)
        page.wait_for_timeout(350)
        if os.getenv("ARARA_ADMIN_SCREENSHOT"):
            page.screenshot(path=os.environ["ARARA_ADMIN_SCREENSHOT"], full_page=True)
        for tab in ["geral", "http", "servicos", "cron", "eventos", "operacoes"]:
            page.click('[data-view="' + tab + '"]')
        assert page.evaluate("localStorage.length+sessionStorage.length") == 0
        page.click("#logout")
        assert page.input_value("#secret") == "" and not page.is_visible("#shell")
        assert all(url.startswith(base + "/") for url in urls)
        assert not errors, errors
        print("Admin. Chromium", browser.version, "perfis, sagas, gRPC, gateway e reenvio verificados.")
        browser.close()


def check_cluster(base):
    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=os.getenv("CHROMIUM_BIN"), headless=True,
                                     args=["--disable-dev-shm-usage", "--disable-gpu"])
        page = browser.new_page(viewport={"width": 1420, "height": 1120}, locale="pt-BR")
        page.set_default_timeout(10000)
        errors = []
        page.on("pageerror", lambda error: errors.append(str(error)))
        page.goto(base + "/admin#instancias")
        page.fill("#secret", os.environ["E2E_OBSERVER_TOKEN"])
        page.click("#signin button")
        page.wait_for_selector("#instanceList tbody tr")
        rows = page.locator("#instanceList tbody tr")
        assert rows.count() == 3
        page.select_option("#instanceFilter", "local")
        assert rows.count() == 1 and "loja-01" in rows.inner_text()
        page.select_option("#instanceFilter", "active")
        page.fill("#instanceSearch", "loja-03")
        assert rows.count() == 1 and "loja-03" in rows.inner_text()
        page.fill("#instanceSearch", "")
        page.select_option("#instanceFilter", "all")
        for width in (390, 760, 1024, 1420):
            page.set_viewport_size(dict(width=width, height=1120))
            assert page.evaluate("document.documentElement.scrollWidth<=window.innerWidth")
        if os.getenv("ARARA_CLUSTER_SCREENSHOT"):
            page.screenshot(path=os.environ["ARARA_CLUSTER_SCREENSHOT"], full_page=True)
        page.click("#logout")
        assert not page.inner_text("#instanceList") and not errors
        browser.close()
