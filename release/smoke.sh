#!/usr/bin/env bash
# Consome exclusivamente os .crate recém-construídos. O teste não depende da publicação.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
CARGO_TARGET_DIR="$(realpath -m "$CARGO_TARGET_DIR")"
packages="$CARGO_TARGET_DIR/package"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
cd "$stage"
for crate in arara-cli-1.0.0 arara-web-1.0.0 arara-web-macros-1.0.0 arara-db-0.4.0 arara-orm-0.4.1 arara-orm-derive-0.4.0; do
    tar -xzf "$packages/$crate.crate"
    test -s "$crate/LICENSE-MIT" && test -s "$crate/LICENSE-APACHE" || exit 1
done
cargo install --path arara-cli-1.0.0 --debug --locked --root "$stage/installed"
export PATH="$stage/installed/bin:$PATH"
arara new loja
cd loja
grep -Fq 'package = "arara-web"' Cargo.toml
arara generate crud produto nome:string:max=120 preco:i64:min=0 ativo:bool
cat >> Cargo.toml <<'PATCH'

[patch.crates-io]
arara-web = { path = "../arara-web-1.0.0" }
arara-web-macros = { path = "../arara-web-macros-1.0.0" }
arara-db = { path = "../arara-db-0.4.0" }
arara-orm = { path = "../arara-orm-0.4.1" }
arara-orm-derive = { path = "../arara-orm-derive-0.4.0" }
PATCH
cargo check --examples
cargo run --locked -- export openapi > openapi.json
cargo run --locked -- export graphql > schema.graphql
arara sdk openapi --input openapi.json --out rest.ts
arara sdk graphql --input schema.graphql --out graph.ts
grep -q 'createClient' rest.ts
grep -q 'createClient' graph.ts
echo 'CLI, framework, macros, ORM e driver integrados pelos seis pacotes.'
