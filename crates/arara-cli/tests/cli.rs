//! Testes de caixa-preta do binário. Não dependem de rede nem de banco.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "arara-cli-test-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn app(&self) -> PathBuf {
        self.0.join("loja")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn cli(cwd: &Path, args: &[&str], success: bool) {
    let out = Command::new(env!("CARGO_BIN_EXE_arara"))
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.success(),
        success,
        "{args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn new_selects_provider_and_never_replaces_an_existing_project() {
    let tmp = Sandbox::new();
    cli(&tmp.0, &["new", "loja", "--db", "mysql"], false);
    cli(
        &tmp.0,
        &["new", "loja", "--arara-path", "inexistente"],
        false,
    );
    assert!(!tmp.app().exists());
    cli(&tmp.0, &["new", "loja", "--git", "--db", "oracle"], true);
    let app = tmp.app();
    cli(&tmp.0, &["new", "loja"], false);
    let manifest = fs::read_to_string(app.join("Cargo.toml")).unwrap();
    assert!(manifest.contains("tag = \"v1.0.0\""));
    assert!(manifest.contains("[\"crud\", \"oracle\"]"));
    assert!(
        fs::read_to_string(app.join("src/main.rs"))
            .unwrap()
            .contains("Database::from_oracle")
    );
    for example in ["macros", "cron", "events", "admin", "discovery"] {
        assert!(app.join(format!("examples/{example}.rs")).is_file());
    }
    assert!(app.join(".env.example").is_file());
    assert!(!app.join(".env").exists());
}

#[test]
fn defaults_to_postgres_and_registers_typed_resources_together() {
    let tmp = Sandbox::new();
    cli(&tmp.0, &["new", "loja"], true);
    let app = tmp.app();
    let manifest = fs::read_to_string(app.join("Cargo.toml")).unwrap();
    assert!(manifest.contains("[\"crud\", \"postgres\"]"));
    assert!(manifest.contains("path = "));
    cli(
        &app,
        &[
            "generate",
            "crud",
            "produto",
            "nome:string:max=120",
            "preco:i64:min=0",
            "ativo:bool",
        ],
        true,
    );
    cli(
        &app,
        &[
            "generate",
            "crud",
            "contato",
            "email:email",
            "--table",
            "agenda",
        ],
        true,
    );
    let dir = app.join("src/api");
    let registry = fs::read_to_string(dir.join("mod.rs")).unwrap();
    assert!(registry.contains("app.resource::<produto::Produto>()"));
    assert!(registry.contains("app.resource::<contato::Contato>()"));
    let product = fs::read_to_string(dir.join("produto.rs")).unwrap();
    assert!(product.contains("path: \"/produtos\""));
    assert!(product.contains("errors.integer(\"preco\", self.preco, 0, i64::MAX)"));
    assert!(product.contains("errors.text(\"nome\", &self.nome, 1, 120)"));
    assert!(product.contains("kind: Kind::Boolean"));
    assert!(product.contains("#[serde(deny_unknown_fields)]"));
    let dto = product
        .split("pub struct Input {")
        .nth(1)
        .unwrap()
        .split('}')
        .next()
        .unwrap();
    assert!(!dto.contains("id:"));
    let contact = fs::read_to_string(dir.join("contato.rs")).unwrap();
    assert!(contact.contains("path: \"/agenda\""));
    assert!(contact.contains("errors.email(\"email\", &self.email)"));
    assert!(contact.contains("fields: &[Field {"));
}

#[test]
fn rejects_reserved_words_injection_and_ambiguous_rules_before_writing() {
    let tmp = Sandbox::new();
    cli(&tmp.0, &["new", "loja"], true);
    let app = tmp.app();
    for name in [
        "../escape",
        "mod",
        "self",
        "input",
        "serialize",
        "deserialize",
        "errors",
        "validation_errors",
        "resource",
        "a__b",
        "a-b",
        "doc",
    ] {
        cli(&app, &["generate", "crud", name, "nome:string"], false);
    }
    for arg in [
        "id:i64",
        "gen:string",
        "user:i64",
        "bad):i64",
        "nome:string:max=1001",
        "n:i64:min=2:max=-1",
        "n:i64:min=1:min=1",
        "n:bool:min=0",
        "n:email:max=4",
        "n:float",
    ] {
        cli(&app, &["generate", "crud", "item", arg], false);
    }
    for table in [
        "../produtos",
        "realm",
        "docs",
        "admin",
        "health",
        "metrics",
        "gateway",
        "arara_inbox",
        "arara_outbox",
        "arara_outbox_due",
        "join",
        "itens;DROP",
        "arara.teste",
    ] {
        cli(
            &app,
            &["generate", "crud", "item", "ativo:bool", "--table", table],
            false,
        );
    }
    cli(
        &app,
        &["generate", "crud", "item", "x:i64", "x:bool"],
        false,
    );
    assert_eq!(fs::read_dir(app.join("src/api")).unwrap().count(), 1);
}

#[test]
fn generation_preserves_user_edits_and_refuses_duplicate_routes() {
    let tmp = Sandbox::new();
    cli(&tmp.0, &["new", "loja"], true);
    let app = tmp.app();
    cli(&app, &["generate", "crud", "produto", "nome:string"], true);
    let dir = app.join("src/api");
    let custom = "// personalizado";
    fs::write(dir.join("produto.rs"), custom).unwrap();
    cli(&app, &["generate", "crud", "produto", "codigo:i64"], false);
    cli(
        &app,
        &[
            "generate",
            "crud",
            "item",
            "codigo:i64",
            "--table",
            "produtos",
        ],
        false,
    );
    assert_eq!(fs::read_to_string(dir.join("produto.rs")).unwrap(), custom);
    fs::write(dir.join("mod.rs"), custom).unwrap();
    cli(&app, &["generate", "crud", "item", "codigo:i64"], false);
    assert_eq!(fs::read_to_string(dir.join("mod.rs")).unwrap(), custom);
    assert!(!dir.join("item.rs").exists());
    assert!(!dir.join(".arara-next").exists());
}

#[cfg(unix)]
#[test]
fn refuses_a_symlinked_api_directory() {
    let tmp = Sandbox::new();
    cli(&tmp.0, &["new", "loja"], true);
    let app = tmp.app();
    let dir = app.join("src/api");
    let outside = tmp.0.join("external");
    fs::rename(&dir, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &dir).unwrap();
    cli(&app, &["generate", "crud", "item", "nome:string"], false);
    assert_eq!(fs::read_dir(outside).unwrap().count(), 1);
}

#[test]
fn public_registry_uses_the_framework_package_and_preserves_the_rust_name() {
    let tmp = Sandbox::new();
    cli(&tmp.0, &["new", "loja", "--registry", "--git"], false);
    cli(
        &tmp.0,
        &["new", "loja", "--registry", "--arara-path", "."],
        false,
    );
    cli(&tmp.0, &["new", "loja", "--registry"], true);
    let manifest = fs::read_to_string(tmp.app().join("Cargo.toml")).unwrap();
    assert!(manifest.contains(r#"arara = { package = "arara-web", version = "1.0.0","#));
    assert!(!manifest.contains("git ="));
}
