# Arara documentation site

The [English site](https://maquineh.github.io/arara/) is the default. The
[Brazilian Portuguese site](https://maquineh.github.io/arara/pt-BR/) uses
the same guide paths under `/pt-BR/`. The language switch opens the matching
page. Each language has a separate search index.

## Edit a guide

1. Edit `docs/<slug>.md` and `docs/pt-BR/<slug>.md` together. Keep the title
   on line one and the language selector on line three, with a blank line
   after each. Use relative Markdown links to other guides and repository files.
2. For a new guide, add a single `- [Title](slug.md)` entry in the appropriate
   section of both documentation indexes. The indexes supply the sidebar.
3. Edit the root README files for the quick start pages. The version comes
   from the root Cargo manifest.

## Preview locally

From the repository root, use Python 3.12 and a temporary directory outside
the working tree. These POSIX shell commands serve the site at the same
project path as GitHub Pages.

```sh
preview=$(mktemp -d)
python3.12 -m venv "$preview/venv"
. "$preview/venv/bin/activate"
python -m pip install --require-hashes --only-binary=:all: -r site/requirements.txt
python site/build.py
python site/check.py
mkdir "$preview/www"
ln -s "$PWD/_site" "$preview/www/arara"
python -m http.server 8000 --bind 127.0.0.1 --directory "$preview/www"
```

Open [the local site](http://127.0.0.1:8000/arara/). Rebuild and check after
editing the sources. The build replaces `_site/` each time.

## Publish

The [Documentation workflow](../.github/workflows/pages.yml) checks both
languages before deploying the generated site. Changes to the documentation,
renderer, artwork, workflow or root Cargo manifest on `main` trigger it.
To republish without a source change, run **Documentation** from GitHub
Actions on `main`. Only the generated `_site/` directory is deployed.
