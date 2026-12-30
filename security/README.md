# Rust security checks

[Português do Brasil](README.pt-BR.md)

Arara runs security checks for pull requests, pushes to main, weekly on Monday at 08:23 UTC and on manual dispatch. The manual release workflow calls the same checks before its simulation, Oracle or publication job. Review their results in the Actions run. Enforcing checks before a merge is a separate repository setting.

| Check | What a failure means |
| --- | --- |
| Dependencies | A locked package matches a RustSec vulnerability, or the audit could not complete. Review the advisory and dependency chain. Maintenance warnings are reported separately. |
| Secrets | Gitleaks found a possible credential in Git history or the checked-out files, or the scan could not complete. Output is redacted. If a credential is real, revoke or rotate it. |
| Clippy | The compiler rejected the code, a correctness or suspicious-code lint failed, or Rust reported forbidden unsafe code. The command checks local workspace targets with all features. Third-party unsafe implementations are outside this check. |
| Tests | A workspace failed to build or a test failed. The main workspace and the Kubernetes operator have independent results. Tests marked ignored by their authors are listed as such. |
| OIDC login and Keycloak permissions | The focused suite uses local providers and temporary keys. It covers login, session expiry, invalid tokens and access decisions at protected routes. A missing credential should get 401. A valid identity without the required role should get 403. |

## Use in another repository

Copy this starter into the consumer's workflow directory. Replace `APPROVED_COMMIT_SHA` with the full commit containing the reviewed reusable workflow after publication. A project with a single Cargo workspace can omit `manifests`. Every listed workspace needs a committed lockfile. Choose a compatible Rust version and a feature set that builds together on Ubuntu x86-64.

```yaml
name: Rust security
on:
  pull_request:
  push:
    branches: [main]
  schedule:
    - cron: '23 8 * * 1'
permissions:
  contents: read
jobs:
  security:
    uses: maquineh/arara/.github/workflows/rust-security.yml@APPROVED_COMMIT_SHA
    with:
      toolchain: '1.98.0'
      manifests: '["Cargo.toml"]'
```

The called workflow checks out the consumer's commit and runs its own tests. For a service with authentication, include tests for unauthenticated access, the wrong role or tenant, and an authorized request. Arara keeps its dedicated identity job in the caller. Projects can also vendor the reusable YAML and call it with a relative path.

To reproduce Arara's focused suite locally, run `cargo +1.98.0 test --locked -p arara --features auth,keycloak --lib --test oidc`. To inspect a dependency finding, run `cargo tree --locked --workspace --all-features -i PACKAGE`. Scanner releases and checkout are pinned in the workflow. Review the release and update the checksum or commit when upgrading them.
