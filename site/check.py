"""Validate the bilingual GitHub Pages build without making network requests."""

from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urljoin, urlsplit

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "_site"
BASE = "https://maquineh.github.io/arara/"
SITE = urlsplit(BASE)


class Page(HTMLParser):
    def __init__(self, path):
        super().__init__()
        self.lang = None
        self.headings = 0
        self.ids = set()
        self.links = []
        self.canonical = []
        self.alternates = []
        self.feed(path.read_text(encoding="utf-8"))
        self.close()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "html":
            self.lang = attrs.get("lang")
        if tag == "h1":
            self.headings += 1
        if "id" in attrs:
            self.ids.add(attrs["id"])
        for key in ("href", "src"):
            if key in attrs:
                self.links.append((tag, attrs[key] or ""))
        if tag == "link":
            rel = attrs.get("rel", "").split()
            if "canonical" in rel:
                self.canonical.append(attrs.get("href"))
            if "alternate" in rel and "hreflang" in attrs:
                self.alternates.append((attrs["hreflang"], attrs.get("href")))


def main():
    pages = {p.relative_to(OUTPUT).as_posix(): Page(p) for p in OUTPUT.rglob("*.html")}
    errors = []
    checked = 0
    for prefix in ("", "pt-BR/"):
        expected = 1 + len(list((ROOT / "docs" / prefix).glob("*.md")))
        found = sum(name.startswith("pt-BR/") == bool(prefix) for name in pages)
        if found != expected or prefix + "index.html" not in pages:
            errors.append(f"{prefix or 'en'} expected a home page and {expected} pages, found {found}")

    for name, page in pages.items():
        route = name.removesuffix("index.html")
        lang = "pt-BR" if route.startswith("pt-BR/") else "en"
        slug = route.removeprefix("pt-BR/")
        en, pt = BASE + slug, BASE + "pt-BR/" + slug
        canonical = BASE + route
        alternate = en if lang == "pt-BR" else pt
        if page.lang != lang or page.headings != 1:
            errors.append(f"{name} expected lang={lang} and one H1")
        if page.canonical != [canonical]:
            errors.append(f"{name} expected canonical {canonical}")
        expected = {"en": en, "pt-BR": pt, "x-default": en}
        if len(page.alternates) != 3 or dict(page.alternates) != expected:
            errors.append(f"{name} incorrect alternate language links")
        switched = False
        for tag, link in page.links:
            url = urlsplit(urljoin(canonical, link))
            if url.scheme not in ("http", "https") or url.netloc != SITE.netloc:
                continue
            checked += 1
            if not url.path.startswith(SITE.path):
                errors.append(f"{name} link leaves the project prefix: {link}")
                continue
            target = unquote(url.path[len(SITE.path):])
            if not target or target.endswith("/"):
                target += "index.html"
            if tag == "a" and BASE + target.removesuffix("index.html") == alternate:
                switched = True
            if target in pages:
                if url.fragment and unquote(url.fragment) not in pages[target].ids:
                    errors.append(f"{name} missing anchor: {link}")
            elif not (OUTPUT / target).resolve().is_relative_to(OUTPUT) or not (OUTPUT / target).is_file():
                errors.append(f"{name} missing target: {link}")
        if not switched:
            errors.append(f"{name} missing language switch to {alternate}")

    if errors:
        raise SystemExit("\n".join(errors[:30]) + f"\n{len(errors)} errors")
    print(f"Verified {len(pages)} pages and {checked} local links in English and Brazilian Portuguese.")


if __name__ == "__main__":
    main()
