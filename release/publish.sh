#!/usr/bin/env bash
# Somente a opção --publish escreve no registro público.
set -euo pipefail
cd "$(dirname "$0")/.."
case "${1:-check}" in
    check|--dry-run|--publish) mode=${1:-check} ;;
    *) echo "use bash release/publish.sh [check|--dry-run|--publish]" >&2; exit 2 ;;
esac
[[ $# -le 1 ]] || exit 2
if [[ "$mode" == --publish && -z "${CARGO_REGISTRY_TOKEN:-}" ]]; then
    echo "CARGO_REGISTRY_TOKEN ausente. Nenhum pacote enviado." >&2
    exit 2
fi
# O token só entra no ambiente do comando de envio.
registry_token="${CARGO_REGISTRY_TOKEN:-}"
unset CARGO_REGISTRY_TOKEN
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
CARGO_TARGET_DIR="$(realpath -m "$CARGO_TARGET_DIR")"
root="$PWD"
python3 release/stage.py "$stage/public"
cd "$stage/public"
cargo package --workspace --locked --all-features
bash "$root/release/smoke.sh"
if [[ "$mode" == check ]]; then
    exit 0
fi
cargo publish --registry crates-io --workspace --locked --all-features --dry-run
if [[ "$mode" == --publish ]]; then
    CARGO_REGISTRY_TOKEN="$registry_token" cargo publish --registry crates-io --workspace --locked --all-features
fi
