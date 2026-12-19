"""Compile Arara Markdown to a static, bilingual GitHub Pages project site."""
import json
import re
import shutil
import tomllib
from collections import Counter
from html import escape as esc
from pathlib import Path
from urllib.parse import quote, unquote, urlsplit

from markdown_it import MarkdownIt
from pygments import highlight
from pygments.formatters import HtmlFormatter
from pygments.lexers import get_lexer_by_name
from pygments.util import ClassNotFound

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
OUT = ROOT / "_site"
GITHUB = "https://github.com/maquineh/arara"
PREFIX = "/arara/"
ORIGIN = "https://maquineh.github.io"
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]
LANGS = ("en", "pt-BR")
MD = MarkdownIt("commonmark", {"html": False}).enable(["table", "strikethrough"])
FORMAT = HtmlFormatter(nowrap=True)


def home(lang):
    return PREFIX + ("pt-BR/" if lang == "pt-BR" else "")


def file_url(path):
    lang = "pt-BR" if "pt-BR" in path.parts or path.name == "README.pt-BR.md" else "en"
    if path.parent == ROOT:
        return home(lang) + "quickstart/"
    return home(lang) + ("" if path.stem == "README" else path.stem + "/")


def public_link(source, href):
    parts = urlsplit(href)
    if parts.scheme or parts.netloc or not parts.path:
        return href
    path = (source.parent / unquote(parts.path)).resolve()
    repo_path = path.relative_to(ROOT).as_posix()
    if not path.exists():
        raise ValueError(f"Missing target {href} in {source.name}")
    if path.suffix == ".md":
        dest = file_url(path)
    elif path.suffix == ".png" and path.parent == ROOT / "docs":
        dest = PREFIX + "assets/" + quote(path.name)
    else:
        kind = "tree" if path.is_dir() else "blob"
        dest = f"{GITHUB}/{kind}/main/{quote(repo_path)}"
    return dest + ("#" + parts.fragment if parts.fragment else "")


ICONS = {
    "arrow": "M4 12h15m-6-6 6 6-6 6",
    "down": "m6 9 6 6 6-6",
    "external": "M6 18 18 6M7 6h11v11",
    "menu": "M3 6h18M3 12h18M3 18h18",
    "close": "M6 6l12 12M18 6 6 18",
    "search": "M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 1 1 15 0ZM16 16l5 5",
    "home": "M3 10l9-7 9 7v11h-7v-7h-4v7H3z",
    "book": "M12 6Q8 3 2 5v14q6-2 10 1 4-3 10-1V5q-6-2-10 1Zm0 0v14",
    "copy": "M9 9h12v12H9zM15 6V3H3v12h3",
    "cli": "M2 4h20v16H2zM6 9l3 3-3 3m6 0h5",
    "orm": "M3 6a9 3 0 1 1 18 0 9 3 0 1 1-18 0Zm0 0v12a9 3 0 0 0 18 0V6M3 12a9 3 0 0 0 18 0",
    "login": "M12 2 3 6v6q1 7 9 10 8-3 9-10V6zM8.5 12l2.5 2.5 5-5",
    "sdk": "m7 7-5 5 5 5m10-10 5 5-5 5M14 4l-4 16",
    "events": "M3 12h4l3-8 4 16 3-8h4",
    "kubernetes": "M12 2l10 5-10 5L2 7zM2 12l10 5 10-5M2 17l10 5 10-5",
}


def icon(name):
    return f'<svg aria-hidden="true" viewBox="0 0 24 24"><path d="{ICONS[name]}"/></svg>'


def code_block(tokens, index, options, env):
    token = tokens[index]
    syntax = (token.info.strip().split() or ["text"])[0]
    try:
        content = highlight(token.content, get_lexer_by_name(syntax), FORMAT)
    except ClassNotFound:
        content = esc(token.content)
    label = "Copiar código" if env["pt"] else "Copy code"
    return (f'<div class="snippet"><div class="code-head"><span>{esc(syntax)}</span>'
            f'<button class="copy" aria-label="{label}">{icon("copy")}</button></div>'
            f'<pre tabindex="0"><code>{content}</code></pre></div>\n')


MD.renderer.rules["fence"] = code_block
MD.renderer.rules["table_open"] = lambda *args: '<div class="scroll"><table>'
MD.renderer.rules["table_close"] = lambda *args: '</table></div>\n'


def render(source, pt):
    """Use the Markdown title and language selector in the site header."""
    first, _, selector, _, body = source.read_text().split("\n", 4)
    if not first.startswith("# ") or "Português (Brasil)" not in selector:
        raise ValueError(f"Expected title and language switcher in {source}")
    title = first[2:].strip()
    tokens = MD.parse(body)
    seen, toc, words = Counter(), [], []
    for i, token in enumerate(tokens):
        if token.type == "heading_open":
            text = tokens[i + 1].content.replace("`", "")
            slug = re.sub(r"[^\w -]", "", text.lower()).replace(" ", "-")
            seen[slug] += 1
            anchor = slug if seen[slug] == 1 else f"{slug}-{seen[slug]-1}"
            token.attrSet("id", anchor)
            if token.tag == "h2":
                toc.append((anchor, text))
        if token.type == "inline":
            for child in token.children:
                for attr in ("href", "src"):
                    if dest := child.attrGet(attr):
                        child.attrSet(attr, public_link(source, dest))
                if child.type == "image":
                    child.attrSet("loading", "lazy")
                if child.type in ("text", "code_inline"):
                    words.append(child.content)
    page = MD.renderer.render(tokens, MD.options, {"pt": pt})
    return title, page, toc, " ".join(" ".join(words).split())


def nav_groups(index):
    groups = []
    for section in index.read_text().split("\n## ")[1:]:
        heading, _, body = section.partition("\n")
        links = re.findall(r"^- \[(.*?)\]\(([\w-]+)\.md\)$", body, re.M)
        if links:
            groups.append((heading, links))
    slugs = [slug for _, links in groups for _, slug in links]
    if sorted(slugs) != sorted(f.stem for f in index.parent.glob("*.md") if f != index):
        raise ValueError(f"Check guide list and duplicates in {index}")
    return groups


def sidebar(groups, current, pt, base):
    def nav(slug, name, glyph=""):
        url = base + (slug + "/" if slug else "")
        active = ' aria-current="page"' if current == slug else ""
        return f'<a href="{url}"{active}>{icon(glyph) if glyph else ""}{esc(name)}</a>'

    result = nav("", "Visão geral" if pt else "Overview", "home")
    result += nav("quickstart", "Início rápido" if pt else "Quick start", "book")
    result += '<div class="rail-label">' + ("Guias" if pt else "Guides") + '</div>'
    for position, (heading, links) in enumerate(groups):
        expanded = any(slug == current for _, slug in links) or (not current and position == 0)
        entries = "".join(nav(slug, name) for name, slug in links)
        result += (f'<details{" open" if expanded else ""}><summary>{esc(heading)}{icon("down")}'
                   f'</summary><div>{entries}</div></details>')
    return result


CARDS = [
    ("cli", "Build a REST API", "Crie uma API REST",
     "Generate a project, validate input and add CRUD routes.",
     "Gere um projeto, valide os dados e crie rotas CRUD."),
    ("orm", "Arara ORM", "Arara ORM",
     "Map models, run migrations and query relationships.",
     "Mapeie modelos, execute migrations e consulte relações."),
    ("login", "Authentication", "Autenticação",
     "Configure OpenID Connect, sessions and account linking.",
     "Configure OpenID Connect, sessões e vínculos de contas."),
    ("sdk", "TypeScript SDKs", "SDKs TypeScript",
     "Create typed clients from OpenAPI and GraphQL.",
     "Crie clientes tipados a partir de OpenAPI e GraphQL."),
    ("events", "Events", "Eventos",
     "Deliver events across replicas with Redis Pub/Sub.",
     "Distribua eventos entre réplicas com Redis Pub/Sub."),
    ("kubernetes", "Kubernetes", "Kubernetes",
     "Deploy with Helm and manage schema changes with Jobs.",
     "Implante com Helm e gerencie migrações com Jobs."),
]


def welcome(pt, base):
    def t(en, br):
        return br if pt else en
    cards = "".join(
        f'<a class="card {slug}" href="{base}{slug}/"><span class="badge">{icon(slug)}</span>'
        f'<h3>{t(name, label)} {icon("arrow")}</h3><p>{t(en, br)}</p></a>'
        for slug, name, label, en, br in CARDS
    )
    return f"""
    <section class="hero">
      <div class="intro">
        <div class="eyebrow">{t("Documentation", "Documentação")} <span>v{VERSION}</span></div>
        <h1>{t("Arara for Rust", "Arara para Rust")}</h1>
        <p>{t("Build APIs with Sinatra-style routes, OpenID Connect and a standalone ORM for PostgreSQL and Oracle.",
               "Crie APIs com rotas inspiradas no Sinatra, OpenID Connect e um ORM independente para PostgreSQL e Oracle.")}</p>
        <div class="actions"><a class="primary" href="{base}quickstart/">{t("Quick start", "Início rápido")}{icon("arrow")}</a>
        <a href="#guides">{t("All guides", "Todos os guias")}{icon("down")}</a></div>
      </div>
      <img alt="" src="{PREFIX}assets/flight.svg" width="340" height="205">
    </section>
    <section class="picks">
      <h2>{t("Popular guides", "Guias em destaque")}</h2>
      <div class="cards">{cards}</div>
    </section>"""


def shell(lang, slug, source, title, article, toc, group, groups, description):
    pt = lang == "pt-BR"

    def t(en, br):
        return br if pt else en

    base = home(lang)
    paths = {key: home(key) + (slug + "/" if slug else "") for key in LANGS}
    alternate = "".join(f'<link rel="alternate" hreflang="{k}" href="{ORIGIN}{v}">\n'
                        for k, v in {**paths, "x-default": paths["en"]}.items())
    switch = "".join(f'<a href="{paths[k]}" hreflang="{k}" lang="{k}"'
                     + (' aria-current="true"' if lang == k else "")
                     + f'><span>{label}</span><b>{short}</b></a>'
                     for k, label, short in [("en", "English", "EN"), ("pt-BR", "Português", "PT-BR")])
    name = esc(title)
    if slug == "quickstart":
        name = t("Quick start", "Início rápido")
    if not slug:
        introduction = welcome(pt, base)
    else:
        introduction = f'<div class="crumb"><a href="{base}">Arara</a> / {esc(group)}</div><h1>{name}</h1>'
    links = "".join(f'<a href="#{esc(anchor)}">{esc(heading)}</a>' for anchor, heading in toc)
    contents = f'<aside class="toc"><strong>{t("On this page","Nesta página")}</strong>{links}</aside>' if slug and toc else ""
    search = t("Search docs", "Buscar na documentação")
    quick = t("Skip to content", "Ir para o conteúdo")
    source_url = GITHUB + "/blob/main/" + source.relative_to(ROOT).as_posix()
    return f"""<!doctype html>
<html lang="{lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{name} · Arara</title>
<meta name="description" content="{esc(description)}">
<link rel="canonical" href="{ORIGIN}{paths[lang]}">
{alternate}<link rel="icon" type="image/svg+xml" href="{PREFIX}assets/logo.svg">
<link rel="stylesheet" href="{PREFIX}assets/docs.css">
<script defer src="{PREFIX}assets/docs.js"></script>
</head>
<body data-search="{base}search.json">
<a class="skip" href="#main">{quick}</a>
<header><div class="bar">
<button id="nav-toggle" aria-label="{t("Menu","Menu")}" aria-controls="sidebar" aria-expanded="false">{icon("menu")}</button>
<a class="brand" href="{base}"><img src="{PREFIX}assets/logo.svg" width="35" height="35" alt="">Arara<span>Docs</span></a>
<button id="search-open" aria-label="{search}">{icon("search")}<span>{search}</span><kbd>/</kbd></button>
<div class="tools"><nav class="switch" aria-label="{t("Language","Idioma")}">{switch}</nav>
<a class="github" href="{GITHUB}">GitHub {icon("external")}</a></div>
</div></header>
<div class="layout">
<button id="shade" aria-label="{t("Close menu","Fechar menu")}" tabindex="-1"></button>
<aside id="sidebar"><nav aria-label="{t("Documentation","Documentação")}">{sidebar(groups,slug,pt,base)}</nav></aside>
<main id="main" class="{'guide' if slug else 'home'}">
<div class="reading">{introduction}
<article id="guides">{article}</article>
<footer><a href="{source_url}">{t("View source","Ver código-fonte")} {icon("external")}</a><a href="#main">{t("Back to top","Voltar ao início")} ↑</a></footer>
</div>{contents}
</main>
</div>
<dialog id="search" aria-label="{search}">
<div class="find">{icon("search")}<input type="search" id="search-query" role="combobox" aria-expanded="true" aria-controls="search-results" autocomplete="off" aria-label="{search}" placeholder="{search}…"><button id="search-close" aria-label="{t("Close","Fechar")}">{icon("close")}</button></div>
<div id="search-results" role="listbox" aria-label="{t("Results","Resultados")}"></div>
</dialog>
</body></html>
"""


def build():
    if OUT.is_symlink():
        raise ValueError("Expected a local _site directory")
    if OUT.exists():
        shutil.rmtree(OUT)
    assets = OUT / "assets"
    assets.mkdir(parents=True)
    for path in (HERE / "docs.js", HERE / "docs.css", ROOT / "src/admin/logo.svg",
                 ROOT / "src/portal/flight.svg", *(ROOT / "docs").glob("*.png")):
        shutil.copyfile(path, assets / path.name)
    urls = []
    for lang in LANGS:
        pt = lang == "pt-BR"
        docs = ROOT / ("docs/pt-BR" if pt else "docs")
        groups = nav_groups(docs / "README.md")
        by_slug = {slug: heading for heading, links in groups for _, slug in links}
        sources = [ROOT / ("README.pt-BR.md" if pt else "README.md"), *sorted(docs.glob("*.md"))]
        search = []
        for source in sources:
            route = file_url(source)
            slug = route.removeprefix(home(lang)).strip("/")
            title, html, toc, text = render(source, pt)
            group = by_slug.get(slug, "Documentação" if pt else "Documentation")
            page = shell(lang, slug, source, title, html, toc, group, groups, text[:160])
            dest = OUT / route.removeprefix(PREFIX) / "index.html"
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(page, encoding="utf-8")
            urls.append(ORIGIN + route)
            search.append(dict(title=title if slug != "quickstart" else ("Início rápido" if pt else "Quick start"),
                               group=group, url=route, headings=[h for _, h in toc], text=text))
        index = OUT / home(lang).removeprefix(PREFIX) / "search.json"
        index.write_text(json.dumps(search, ensure_ascii=False), encoding="utf-8")
    (OUT / "sitemap.xml").write_text('<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">'
                                    + "".join(f"<url><loc>{esc(s)}</loc></url>" for s in urls) + "</urlset>")
    print(f"Built {len(urls)} static pages.")


if __name__ == "__main__":
    build()
