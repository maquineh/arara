"""Cria uma árvore pública isolada e não altera o checkout de desenvolvimento."""
from pathlib import Path
import re
import shutil
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
NAMES = {"arara": "arara-web", "arara-macros": "arara-web-macros"}


def manifest(path):
    return tomllib.loads(path.read_text(encoding="utf8"))


def replace(path, before, after):
    data = path.read_text(encoding="utf8")
    if before not in data:
        raise ValueError(f"entrada inesperada em {path.name}: {before}")
    path.write_text(data.replace(before, after), encoding="utf8")


def prepare(output):
    if output.is_relative_to(ROOT):
        raise ValueError("use um diretório novo fora do repositório")
    output.mkdir(parents=True, exist_ok=False)
    project = manifest(ROOT / "Cargo.toml")
    versions = {}
    for folder in [".", *project["workspace"]["members"]]:
        package = manifest(ROOT / folder / "Cargo.toml")["package"]
        versions[package["name"]] = package["version"]
    if set(versions) != {"arara", "arara-macros", "arara-db", "arara-orm",
                        "arara-orm-derive", "arara-cli"}:
        raise ValueError("revise a lista de pacotes da versão")

    def copy(relative):
        src = ROOT / relative
        if src.is_symlink() or not src.resolve().is_relative_to(ROOT):
            raise ValueError("link inesperado na distribuição")
        target = output / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, target)

    # Somente fontes, dados incorporados e exemplos necessários para o Cargo.
    for folder in [".", *project["workspace"]["members"]]:
        orig = ROOT / folder
        name = manifest(orig / "Cargo.toml")["package"]["name"]
        copy(Path(folder) / "Cargo.toml")
        for tree in ["src", "examples", "templates", "benches"]:
            for f in (orig / tree).rglob("*"):
                if f.is_file():
                    if f.suffix not in {".rs", ".js", ".html", ".svg", ".css", ".txt",
                                        ".gz", ".in", ".ts", ".json", ".graphql"} and f.name not in {"NOTICE","LICENSE"}:
                        raise ValueError(f"arquivo inesperado em {tree}: {f.name}")
                    copy(f.relative_to(ROOT))
        for license_file in ["LICENSE-APACHE", "LICENSE-MIT"]:
            shutil.copyfile(ROOT / license_file, output / folder / license_file)
        dest = output / folder / "Cargo.toml"
        replace(dest, "publish = false", 'publish = ["crates-io"]')
        if name in NAMES:
            replace(dest, f'name = "{name}"', f'name = "{NAMES[name]}"')
        if name == "arara":
            with dest.open("a", encoding="utf8") as f:
                f.write('\n[lib]\nname = "arara"\n')
        for dep, spec in manifest(dest)["dependencies"].items():
            if isinstance(spec, dict) and "path" in spec:
                alias = f'package = "{NAMES[dep]}", ' if dep in NAMES else ""
                replace(dest, dep + ' = { path = ', dep + ' = { ' + alias +
                        f'version = "={versions[dep]}", path = ')
        package = manifest(dest)["package"]
        (output / folder / "README.md").write_text(
            f"# {package['name']} {package['version']}\n\n{package['description']}.\n\n"
            "Part of the [Arara project](https://github.com/maquineh/arara). "
            "Licensed under MIT or Apache-2.0, at your option.\n\n"
            + ("Use `arara = { package = \"arara-web\", version = \"1\" }`.\n" if name == "arara" else "")
            + ("Install with `cargo install arara-cli --locked` and run `arara --help`.\n" if name == "arara-cli" else ""),
            encoding="utf8")
    for path in ("Cargo.lock", "perf/routes.rs", "sql/oracle.sql"):
        copy(Path(path))
    # A CLI instalada precisa funcionar fora do monorepo, sem o checkout do autor.
    cli = output / "crates/arara-cli"
    generator = cli / "src/project.rs"
    source = generator.read_text(encoding="utf8")
    files = re.findall(r'"\.\./\.\./\.\./(examples/[a-z_]+\.rs)"', source)
    files += ["deploy/" + f for f in re.findall(r'asset!\("([^"]+)"\)', source)]
    for relative in files:
        src = ROOT / relative
        if src.is_symlink() or not src.resolve().is_relative_to(ROOT):
            raise ValueError("asset da CLI fora do repositório")
        dest = cli / "assets" / relative
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, dest)
    replace(generator, "../../../", "../assets/")
    replace(generator, "const FALLBACK: &str = GIT;", "const FALLBACK: &str = REGISTRY;")
    # O lock original inclui todas as dependências externas e suas somas.
    for old, new in NAMES.items():
        replace(output / "Cargo.lock", f'"{old}"', f'"{new}"')


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("uso: python3 release/stage.py DIRETÓRIO_NOVO")
    prepare(Path(sys.argv[1]).resolve())
