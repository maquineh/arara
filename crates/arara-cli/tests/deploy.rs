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
        assert!(ignore.lines().any(|line| line == "!examples/*.rs"));
        for example in ["grpc", "saga", "gateway", "durable"] {
            assert!(manifest.contains(&format!(r#"name = "{example}""#)));
            assert!(
                app.0
                    .join("loja/examples")
                    .join(format!("{example}.rs"))
                    .is_file()
            );
        }
        let compose = app.file("compose.yaml");
        assert!(compose.contains("ARARA_CONTEXT"));
        assert!(compose.contains("127.0.0.1:"));
        assert_eq!(compose.matches("ports:").count(), 1);
        assert!(!compose.contains("ARARA_DEV_NO_AUTH"));
        assert!(compose.contains("profiles: [\"jobs\"]"));
        assert!(compose.contains("stop_grace_period: 60s"));
        assert!(compose.contains("\"events\""));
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
            .args([
                "--profile",
                "jobs",
                "--profile",
                "events",
                "config",
                "--format",
                "json",
            ])
            .env("ARARA_OUTBOX", "1")
            .env("ARARA_DURABLE_BACKEND", "rabbitmq")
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
        let api = &services["api"]["environment"];
        assert_eq!(api["ARARA_DURABLE_BACKEND"], "rabbitmq");
        assert_eq!(api["ARARA_OUTBOX"], "1");
        assert!(
            services["rabbitmq"]["profiles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p == "events")
        );
        assert_eq!(services["postgres"].is_object(), db == "postgres");
    }
}

#[test]
fn platform_templates_include_helm_and_isolate_migrations() {
    let app = Project::new("postgres", false);
    let dir = app.0.join("loja");
    for name in ["grpc", "gateway", "saga", "durable", "graphql", "policies"] {
        assert!(
            app.file(&format!("examples/{name}.rs"))
                .contains("fn main(")
        );
    }
    assert!(
        app.file("Cargo.toml")
            .contains(r#"platform = ["arara/platform"]"#)
    );
    let api = app.file("deploy/kubernetes/api.yaml");
    for value in [
        "/health/ready",
        "/health/live",
        "loja-runtime",
        "readOnlyRootFilesystem: true",
    ] {
        assert!(api.contains(value));
    }
    assert!(!api.contains("loja-ddl"));
    let migration = app.file("deploy/kubernetes/migrate.yaml");
    assert!(migration.contains("suspend: true") && migration.contains("loja-ddl"));
    assert!(app.file("deploy/kubernetes/plan.yaml").contains("loja-ddl"));
    assert!(dir.join("deploy/helm/arara/templates/ops.yaml").is_file());
    assert!(dir.join("deploy/helm/arara/templates/mesh.yaml").is_file());
    assert!(
        app.file("deploy/helm/arara/Chart.yaml")
            .contains("version: 1.0.0")
    );
    for setting in [
        "ARARA_GRAPHQL",
        "ARARA_FLAGS",
        "ARARA_SAGA_SQL",
        "ARARA_EVENT_STORE",
        "ARARA_ADMIN_CLUSTER",
        "ARARA_RESILIENCE",
        "ARARA_MTLS_CERT",
    ] {
        assert!(app.file(".env.example").contains(setting));
        assert!(app.file("compose.yaml").contains(setting));
    }
    assert!(dir.join("deploy/helm/arara/values.schema.json").is_file());
    let result = Command::new(env!("CARGO_BIN_EXE_arara"))
        .current_dir(&app.0)
        .args(["new", "minha_loja", "--db", "oracle"])
        .output()
        .unwrap();
    assert!(result.status.success());
    for file in ["helm/arara/values.yaml", "kubernetes/api.yaml"] {
        let value = fs::read_to_string(app.0.join("minha_loja/deploy").join(file)).unwrap();
        assert!(value.contains("minha-loja-runtime"));
        assert_eq!(value.matches(r#""minha_loja""#).count(), 2);
        assert!(!value.contains("minha_loja-runtime"));
    }
}

#[test]
fn generated_projects_open_in_english_and_link_to_portuguese() {
    for (db, provider, required, excluded) in [
        ("postgres", "Postgres", "PG_ADMIN_PASSWORD", "OCI_DIR"),
        ("oracle", "Oracle", "OCI_DIR", "PG_ADMIN_PASSWORD"),
    ] {
        let app = Project::new(db, false);
        let en = app.file("README.md");
        let pt = app.file("README.pt-BR.md");
        assert!(en.starts_with("# loja\n\n**English**"));
        assert!(en.contains("[Português (Brasil)](README.pt-BR.md)"));
        assert!(pt.contains("[English](README.md)"));
        assert!(en.contains("## Generate your first resource"));
        assert!(pt.contains("## Primeiro recurso"));
        for doc in [en, pt] {
            assert!(doc.contains(provider));
            assert!(doc.contains(required));
            assert!(!doc.contains(excluded));
        }
    }
}
