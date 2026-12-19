//! Verifica os artefatos de implantação sem publicar uma imagem.
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Project(PathBuf);

impl Project {
    fn new(db: &str, git: bool) -> Self {
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        let parent = std::env::temp_dir().join(format!(
            "arara-deploy-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&parent).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_arara"));
        cmd.current_dir(&parent).args(["new", "loja", "--db", db]);
        if git {
            cmd.arg("--git");
        }
        assert!(cmd.output().unwrap().status.success());
        Self(parent)
    }

    fn file(&self, path: &str) -> String {
        let data = fs::read_to_string(self.0.join("loja").join(path)).unwrap();
        for token in [
            "@APP@",
            "@DOCKER@",
            "@DATABASE@",
            "@PG_",
            "@OCI_",
            "@PROVIDER@",
        ] {
            assert!(!data.contains(token), "{path} não interpolou {token}");
        }
        data
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn docker_build_uses_named_context_and_no_secrets_in_either_source_mode() {
    for git in [true, false] {
        let app = Project::new("postgres", git);
        let manifest = app.file("Cargo.toml");
        assert!(manifest.contains("jobs = [\"arara/jobs\"]"));
        assert!(manifest.contains("required-features = [\"jobs\"]"));
        assert_eq!(
            app.file("examples/jobs.rs"),
            include_str!("../../../examples/jobs.rs")
        );
        assert_eq!(
            app.file("examples/controllers.rs"),
            include_str!("../../../examples/controllers.rs")
        );
        let file = app.file("Dockerfile");
        assert!(file.contains("--from=framework"));
        assert!(file.contains("--bin loja --example jobs"));
        assert!(file.contains("USER 10001:10001"));
        assert!(!file.contains(env!("CARGO_MANIFEST_DIR")));
        assert!(!file.contains("PASSWORD"));
        let ignore = app.file(".dockerignore");
        assert_eq!(ignore.lines().next(), Some("**"));
        assert!(ignore.contains("**/.env*"));
        let compose = app.file("compose.yaml");
        assert!(compose.contains("ARARA_CONTEXT"));
        assert!(compose.contains("127.0.0.1:"));
        assert_eq!(compose.matches("ports:").count(), 1);
        assert!(!compose.contains("ARARA_DEV_NO_AUTH"));
        assert!(compose.contains("profiles: [\"jobs\"]"));
        assert!(compose.contains("pg-socket:/var/run/postgresql:ro"));
        assert!(!compose.contains("ARARA_ORACLE_"));
        assert!(
            app.file("docker/init.sql")
                .contains("CREATE ROLE arara LOGIN")
        );
        assert!(app.file("README.md").contains("PG_ADMIN_PASSWORD"));
    }
}

#[test]
fn oracle_is_external_and_uses_read_only_client_mounts() {
    let app = Project::new("oracle", false);
    let compose = app.file("compose.yaml");
    assert!(!compose.contains("postgres"));
    assert!(compose.contains("ARARA_ORACLE_DSN"));
    assert!(compose.contains("OCI_DIR"));
    assert!(compose.contains("ORA_NET_DIR"));
    assert_eq!(compose.matches("create_host_path: false").count(), 2);
    assert!(app.file("Dockerfile").contains("libaio1 libnsl2"));
    assert!(app.file("README.md").contains("OCI_DIR"));
    assert!(!app.0.join("loja/docker/init.sql").exists());
}

#[test]
#[ignore = "requer ARARA_COMPOSE_BIN apontando para o executável docker-compose"]
fn compose_config_resolves_both_backends_and_worker() {
    let binary = std::env::var("ARARA_COMPOSE_BIN").unwrap();
    for db in ["postgres", "oracle"] {
        let app = Project::new(db, false);
        let out = Command::new(&binary)
            .current_dir(app.0.join("loja"))
            .args(["--profile", "jobs", "config", "--format", "json"])
            .env(
                "ARARA_CONTEXT",
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."),
            )
            .env(
                "ARARA_KEYCLOAK_ISSUER",
                "https://id.example.org/realms/loja",
            )
            .env("REDIS_PASSWORD", "test")
            .env("RABBITMQ_PASSWORD", "test")
            .env("PG_ADMIN_PASSWORD", "test")
            .env("PG_APP_PASSWORD", "test")
            .env("OCI_DIR", &app.0)
            .env("ORA_NET_DIR", &app.0)
            .env("ARARA_ORACLE_USER", "test")
            .env("ARARA_ORACLE_PASSWORD", "test")
            .env("ARARA_ORACLE_DSN", "tcps://oracle.example.org:2484/TEST")
            .output()
            .unwrap();
        assert!(out.status.success(), "compose config falhou para {db}");
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let services = &doc["services"];
        assert_eq!(services["api"]["ports"][0]["host_ip"], "127.0.0.1");
        assert_eq!(services["worker"]["command"][0], "work");
        assert_eq!(services["postgres"].is_object(), db == "postgres");
    }
}
