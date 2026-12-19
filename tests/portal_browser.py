"""Teste opcional de ponta a ponta. Veja docs/portal.md."""
import json
import os
from pathlib import Path
import subprocess

from playwright.sync_api import sync_playwright


def check_portal(browser, url, width):
    page = browser.new_page(viewport={"width": width, "height": 920}, locale="pt-BR")
    page.set_default_timeout(5000)
    errors, requests = [], []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.on("request", lambda req: requests.append(req.url))
    page.goto(url)
    page.wait_for_selector("main .hero")
    origin = url.removesuffix("/portal")
    assert page.locator("h1").inner_text() == "API de produtos"
    assert page.locator("main pre").inner_text().startswith("curl -X GET ")
    assert page.locator("header .swagger").get_attribute("href") == "/docs"
    graphql = page.request.get(url + "/meta.json").json()["graphql"]
    graph_link = page.locator('a[download="schema.graphql"]')
    assert (graph_link.get_attribute("hidden") is None) == graphql
    if not graphql:
        assert page.request.get(url + "/schema.graphql").status == 404
    if folder := os.environ.get("ARARA_PORTAL_SCREENSHOTS"):
        page.screenshot(path=Path(folder) / f"portal-{width}.png")

    def fits():
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")

    fits()
    page.click("#downloads summary")
    with page.expect_download() as download:
        page.click('#downloads a[download="openapi.json"]')
    contract = json.loads(download.value.path().read_text())
    assert contract == page.request.get(origin + "/openapi.json").json()
    page.get_by_text("TypeScript", exact=True).click()
    assert "api.listProduto" in page.locator("main pre").inner_text()
    page.context.grant_permissions(["clipboard-read", "clipboard-write"])
    page.click(".copy")
    page.get_by_text("Copiado", exact=True).wait_for()
    assert page.evaluate("navigator.clipboard.readText()") == page.locator("main pre").text_content()

    page.keyboard.press("Control+k")
    page.fill("#query", "post produto")
    page.keyboard.press("Enter")
    page.wait_for_selector("main .path .post")
    assert page.locator("h1 code").text_content() == "/produtos"
    command = page.locator("pre").text_content()
    assert "--data-raw" in command
    payload = json.loads(command.split("--data-raw '")[1][:-1])
    response = page.request.post(origin + "/produtos", data=payload)
    assert response.status == 201
    identifier = response.json()["id"]
    assert page.request.get(origin + "/produtos").json()["items"] == [dict(payload, id=identifier)]
    assert page.request.delete(origin + "/produtos/" + str(identifier)).status == 204
    fits()
    page.locator("main a.type").filter(has_text="Produto.Input").click()
    page.wait_for_selector('main h1:text-is("Produto.Input")')
    assert page.locator("h1").text_content() == "Produto.Input"
    assert "preco_centavos" in page.locator("table").inner_text()
    fits()
    page.click("#search")
    page.fill("#query", "campo_impossivel")
    assert page.locator("#results p").is_visible()
    page.fill("#query", "preco_centavos")
    assert page.locator("#results a").count() == 2
    page.keyboard.press("Escape")
    if width <= 850:
        page.click("#toggle")
    page.click('#sidebar a[href="#sdk"]')
    page.wait_for_selector('main h1:text-is("SDKs TypeScript")')
    assert "arara sdk openapi --input openapi.json --out sdk.ts" in page.locator("pre").first.text_content()
    if graphql:
        assert "arara sdk graphql --input schema.graphql --out graphql.ts" in page.locator("main").inner_text()
        page.click('main a[href="#graphql"]')
        page.wait_for_selector("main .graphql pre")
        query = page.locator("main pre").first.text_content()
        assert query == "query Versao { araraVersion }"
        result = page.request.post(origin + "/graphql", data=dict(query=query))
        assert result.json()["data"]["araraVersion"] == contract["info"]["version"]
        assert page.locator("main pre").last.text_content() == page.request.get(url + "/schema.graphql").text()
    fits()
    assert not errors, errors
    assert all(req.startswith(origin + "/portal") for req in requests), requests
    page.close()


def check_protected_contract(browser, url):
    """Simula as extensões de segurança que o CRUD acrescenta em produção."""
    page = browser.new_page(viewport={"width": 390, "height": 880})
    page.set_default_timeout(5000)
    spec = page.request.get(url + "/openapi.json").json()
    op = spec["paths"]["/produtos"]["get"]
    op["security"] = [{"bearerAuth": []}]
    op["x-keycloak-role"] = "produtos:read"
    op["parameters"].append({
        "name": "X-Tenant-ID", "in": "header", "required": True, "schema": {"type": "string"}
    })
    title = "<img src=/unexpected>"
    requests = []
    page.on("request", lambda r: requests.append(r.url))
    page.route(url + "/openapi.json", lambda route: route.fulfill(json=spec))
    page.route(url + "/meta.json", lambda route: route.fulfill(json=dict(title=title, graphql=False)))
    page.goto(url)
    assert page.locator("main h1").text_content() == title
    curl = page.locator("main pre").text_content()
    assert "Authorization: Bearer $TOKEN" in curl and "X-Tenant-ID: $TENANT" in curl
    page.click('main a[href="#autenticacao"]')
    page.wait_for_selector("main table")
    assert "produtos:read" in page.locator("main table").text_content()
    assert not page.locator("main input").count()
    page.click("main .route")
    page.wait_for_selector("main .path .get")
    page.reload()
    page.wait_for_selector("main .path .get")
    assert "produtos:read" in page.locator("main .access").text_content()
    assert not page.locator("main input").count()
    assert all(req.startswith(url) for req in requests), requests
    page.close()


def main():
    binary = Path(os.getenv("CARGO_TARGET_DIR", "target")) / "debug/examples/portal"
    env = dict(os.environ)
    env.setdefault("ARARA_PORTAL_DEMO_PORT", "0")
    with subprocess.Popen([binary], env=env, stdout=subprocess.PIPE, text=True) as server:
        try:
            url = server.stdout.readline().strip()
            assert url.startswith("http://127.0.0.1:")
            with sync_playwright() as pw:
                browser = pw.chromium.launch(executable_path=os.getenv("CHROMIUM_BIN"), headless=True)
                for width in (1420, 390, 320, 860):
                    check_portal(browser, url, width)
                check_protected_contract(browser, url)
                browser.close()
        finally:
            server.terminate()


if __name__ == "__main__":
    main()
