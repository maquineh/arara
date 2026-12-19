#!/bin/sh
# Gera os arquivos Rust dos contratos. Requer Cargo e protoc no PATH ou PROTOC.
set -eu
cd "$(dirname "$0")/.."
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT
mkdir "$temp/src"
cat >"$temp/Cargo.toml" <<'TOML'
[package]
name = "arara-proto"
version = "0.0.0"
edition = "2024"
rust-version = "1.88"

[dependencies]
tonic-prost-build = "=0.14.11"
TOML
cat >"$temp/src/main.rs" <<'RS'
fn main() -> std::io::Result<()> {
    for (contract, dir) in [
        ("proto/runtime.proto", "src/grpc"),
        ("proto/catalogo.proto", "tests/grpc"),
    ] {
        std::fs::create_dir_all(dir)?;
        tonic_prost_build::configure()
            .emit_rerun_if_changed(false)
            .out_dir(dir)
            .compile_protos(&[contract], &["proto"])?;
    }
    Ok(())
}
RS
cargo run --quiet --manifest-path "$temp/Cargo.toml"
