#!/usr/bin/env bash
# Esta suíte altera o schema. Crie um usuário descartável novo por execução.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${ARARA_ORACLE_DSN:?defina a DSN tcps://host:porta/servico}"
: "${ARARA_ORACLE_PASSWORD:?forneça a senha via secret}"
: "${ARARA_ORACLE_USER:?forneça o usuário descartável}"
: "${ARARA_ORACLE_TEST_SCHEMA:?confirme o nome do schema descartável}"
if [[ "$ARARA_ORACLE_DSN" != tcps://* ||
      "$ARARA_ORACLE_TEST_SCHEMA" != "$ARARA_ORACLE_USER" ||
      ! "$ARARA_ORACLE_USER" =~ ^ARARA_TEST_[A-Z0-9_]+$ ]]; then
    echo 'Defina um schema vazio ARARA_TEST_* com o mesmo nome do usuário e use TCPS.' >&2
    exit 2
fi
export ARARA_TEST_ACCOUNTS=1 ARARA_ORM_TEST=1 ARARA_CQRS_ORACLE_TEST=1
cargo test --locked --workspace --all-features --no-run
cargo run --locked --no-default-features --features oracle --example oracle19c
result=$(mktemp)
trap 'rm -f "$result"' EXIT
cargo test --locked --workspace --all-features -- --ignored oracle_ --test-threads=1 | tee "$result"
for contract in oracle_live oracle_accounts oracle_oidc oracle_contract oracle_http oracle_automigrate \
                oracle_batch oracle_savepoints oracle_cqrs_contract oracle_audit_transaction \
                oracle_saga_distributed_leases_recovery_and_compensation oracle_web_v3 oracle_values_live \
                oracle_telemetry oracle_model oracle_cascade oracle_joins oracle_lifecycle oracle_migrations \
                oracle_schema_page oracle_uuid_json; do
    grep -Eq "^test (.*::)?$contract \.\.\. ok$" "$result" || {
        echo "Contrato ausente ou sem confirmação de sucesso: $contract" >&2
        exit 1
    }
done
echo 'Suíte Oracle 19c concluída. Descarte o schema de testes após arquivar a evidência.'
