use crate::{Result, generate, schema::identifier};
use std::{fs, path::Path};

const GIT: &str = r#"git = "https://github.com/maquineh/arara.git", tag = "v1.0.0""#;

const REGISTRY: &str = r#"package = "arara-web", version = "1.0.0""#;
const FALLBACK: &str = GIT;

fn dependency(explicit: Option<&Path>) -> Result<String> {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = explicit.unwrap_or(&checkout);
    let is_arara = fs::read_to_string(root.join("Cargo.toml"))
        .is_ok_and(|m| m.lines().any(|s| s.trim() == "name = \"arara\""))
        && root.join("src/lib.rs").is_file();
    if !is_arara {
        if explicit.is_some() {
            return Err("--arara-path exige a raiz do framework Arara".into());
        }
        return Ok(FALLBACK.to_string());
    }
    let path = root.canonicalize()?;
    let path = path
        .to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or("o caminho do framework deve ser UTF-8 sem caracteres de controle")?;
    let escaped = path.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("path = \"{escaped}\""))
}

pub fn create(directory: &str, flags: &[String]) -> Result<()> {
    let dir = Path::new(directory);
    let name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("diretório inválido")?;
    if !identifier(&name.replace('-', "_"))
        || matches!(
            name,
            "build" | "deps" | "examples" | "incremental" | "arara" | "test"
        )
    {
        return Err("use um nome de projeto simples em minúsculas".into());
    }
    let mut db = None;
    let mut path = None;
    let mut remote = None;
    let mut args = flags.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--db" if db.is_none() => db = Some(args.next().ok_or("indique o banco")?.as_str()),
            "--arara-path" if path.is_none() && remote.is_none() => {
                path = Some(Path::new(args.next().ok_or("indique o caminho do Arara")?))
            }
            "--git" if remote.is_none() && path.is_none() => remote = Some(GIT),
            "--registry" if remote.is_none() && path.is_none() => remote = Some(REGISTRY),
            _ => return Err(format!("opção inválida ou repetida: {arg}").into()),
        }
    }
    let db = db.unwrap_or("postgres");
    let (provider, variables) = match db {
        "postgres" => (
            "Postgres",
            "# ARARA_POSTGRES_URL='postgresql://usuario:senha@db.example.org:5432/loja?sslmode=require'\n# ARARA_POSTGRES_CA=/etc/arara/ca.pem\n# PG_ADMIN_PASSWORD=\n# PG_APP_PASSWORD=",
        ),
        "oracle" => (
            "Oracle",
            "# ARARA_ORACLE_DSN=tcps://db.example.org:2484/APP_PDB\n# ARARA_ORACLE_USER=\n# ARARA_ORACLE_PASSWORD=\n# TNS_ADMIN=/etc/arara/oracle\n# OCI_DIR=\n# ORA_NET_DIR=",
        ),
        _ => return Err("use postgres ou oracle".into()),
    };
    let source = match remote {
        Some(value) => value.to_string(),
        None => dependency(path)?,
    };
    let cargo = format!(
        r#"[workspace]

[package]
name = "{name}"
version = "0.1.0"
edition = "2024"
rust-version = "1.89"
publish = false

[features]
default = ["platform"]
platform = ["arara/platform"]
jobs = ["arara/jobs"]

[[example]]
name = "jobs"
required-features = ["jobs"]

[[example]]
name = "grpc"
required-features = ["platform"]

[[example]]
name = "gateway"
required-features = ["platform"]

[[example]]
name = "durable"
required-features = ["platform"]

[[example]]
name = "saga"
required-features = ["platform"]

[[example]]
name = "graphql"
required-features = ["platform"]

[[example]]
name = "policies"
required-features = ["platform"]

[dependencies]
arara = {{ {source}, default-features = false, features = ["crud", "{db}"] }}
serde_json = "1"
serde = {{ version = "1", features = ["derive"] }}
tokio = {{ version = "1", features = ["macros", "rt-multi-thread", "signal"] }}
"#
    );
    let main = include_str!("../templates/main.rs.in")
        .replace("@APP@", name)
        .replace("@DB@", db)
        .replace("@PROVIDER@", provider);
    let config = include_str!("../templates/env.in")
        .replace("@APP@", name)
        .replace("@CONNECTION@", variables);
    let (compose_en, compose_pt) = if db == "postgres" {
        (
            include_str!("../templates/compose-pg.md.in"),
            include_str!("../templates/pt-BR/compose-pg.md.in"),
        )
    } else {
        (
            include_str!("../templates/compose-ora.md.in"),
            include_str!("../templates/pt-BR/compose-ora.md.in"),
        )
    };
    let readme = |template: &str, compose: &str| {
        template
            .replace("@APP@", name)
            .replace("@PROVIDER@", provider)
            .replace("@DOCKER@", compose.trim_end())
    };

    // A criação exclusiva do diretório impede mesclar um projeto com arquivos anteriores.
    fs::create_dir(dir).map_err(|e| format!("falha ao criar {directory}: {e}"))?;
    fs::create_dir(dir.join("examples"))?;
    fs::write(
        dir.join("examples/jobs.rs"),
        include_str!("../../../examples/jobs.rs"),
    )?;
    fs::write(
        dir.join("examples/controllers.rs"),
        include_str!("../../../examples/controllers.rs"),
    )?;
    for (file, source) in [
        ("graphql.rs", include_str!("../../../examples/graphql.rs")),
        ("policies.rs", include_str!("../../../examples/policies.rs")),
        ("grpc.rs", include_str!("../../../examples/grpc.rs")),
        ("gateway.rs", include_str!("../../../examples/gateway.rs")),
        ("durable.rs", include_str!("../../../examples/durable.rs")),
        ("saga.rs", include_str!("../../../examples/saga.rs")),
        ("macros.rs", include_str!("../../../examples/macros.rs")),
        (
            "discovery.rs",
            include_str!("../../../examples/discovery.rs"),
        ),
        ("cron.rs", include_str!("../../../examples/cron.rs")),
        ("events.rs", include_str!("../../../examples/events.rs")),
        ("admin.rs", include_str!("../../../examples/admin.rs")),
    ] {
        fs::write(dir.join("examples").join(file), source)?;
    }
    deployment(dir, name, db == "postgres")?;
    kubernetes(dir, name)?;
    fs::create_dir(dir.join("src"))?;
    fs::create_dir(dir.join("src/api"))?;
    fs::write(dir.join("Cargo.toml"), cargo)?;
    fs::write(dir.join("src/main.rs"), main)?;
    fs::write(dir.join("src/api/mod.rs"), generate::registry(&[]))?;
    fs::write(dir.join(".env.example"), config)?;
    fs::write(
        dir.join(".gitignore"),
        "/target\n*.db\n*.db-*\n*.sqlite*\n.env\n.env.*\n!.env.example\n*.key\n*.pem\n*.p12\n*.sso\n",
    )?;
    fs::write(
        dir.join("README.md"),
        readme(include_str!("../templates/README.md.in"), compose_en),
    )?;
    fs::write(
        dir.join("README.pt-BR.md"),
        readme(include_str!("../templates/pt-BR/README.md.in"), compose_pt),
    )?;
    println!("Aplicação criada em {directory} ({db}). Confira README.md e .env.example.");
    Ok(())
}

/// O contexto do aplicativo é sempre a sua própria pasta. O framework é um
/// contexto separado, tanto para dependências por caminho quanto para Git.
fn deployment(dir: &Path, name: &str, postgres: bool) -> Result<()> {
    let db = if postgres {
        include_str!("../templates/compose-pg.yaml.in")
    } else {
        include_str!("../templates/compose-ora.yaml.in")
    };
    let compose = include_str!("../templates/compose.yaml.in")
        .replace("@APP@", name)
        .replace("@DATABASE@", db.trim_end())
        .replace(
            "@PG_DEPENDENCY@",
            if postgres {
                "      postgres:\n        condition: service_healthy"
            } else {
                ""
            },
        )
        .replace(
            "@PG_SERVICE@",
            if postgres {
                include_str!("../templates/postgres.yaml.in")
            } else {
                ""
            },
        )
        .replace(
            "@PG_VOLUMES@",
            if postgres {
                "  pg-data:\n  pg-socket:"
            } else {
                ""
            },
        );
    let dockerfile = include_str!("../templates/Dockerfile.in")
        .replace("@APP@", name)
        .replace(
            "@OCI_PACKAGES@",
            if postgres { "" } else { " libaio1 libnsl2" },
        );
    fs::write(dir.join("Dockerfile"), dockerfile)?;
    fs::write(
        dir.join(".dockerignore"),
        include_str!("../templates/dockerignore.in"),
    )?;
    fs::write(dir.join("compose.yaml"), compose)?;
    if postgres {
        fs::create_dir(dir.join("docker"))?;
        fs::write(
            dir.join("docker/init.sql"),
            include_str!("../templates/init.sql.in"),
        )?;
    }
    Ok(())
}

/// Copia apenas assets incorporados na CLI, inclusive ao instalar via Git.
fn kubernetes(dir: &Path, name: &str) -> Result<()> {
    let dns = name.replace('_', "-");
    let dir = dir.join("deploy");
    fs::create_dir_all(dir.join("helm/arara/templates"))?;
    fs::create_dir(dir.join("kubernetes"))?;
    macro_rules! asset {
        ($path:literal) => {
            ($path, include_str!(concat!("../../../deploy/", $path)))
        };
    }
    for (file, original) in [
        asset!("helm/arara/Chart.yaml"),
        asset!("helm/arara/values.yaml"),
        asset!("helm/arara/values.schema.json"),
        asset!("helm/arara/templates/_helpers.tpl"),
        asset!("helm/arara/templates/api.yaml"),
        asset!("helm/arara/templates/job.yaml"),
        asset!("helm/arara/templates/ops.yaml"),
        asset!("helm/arara/templates/mesh.yaml"),
        asset!("kubernetes/plan.yaml"),
        asset!("kubernetes/migrate.yaml"),
        asset!("kubernetes/api.yaml"),
    ] {
        let content = if file.ends_with("values.yaml") || file.starts_with("kubernetes/") {
            // O cliente Keycloak deve ter o mesmo nome no host, Compose e
            // cluster. Apenas recursos Kubernetes usam o nome normalizado.
            original
                .split_inclusive('\n')
                .map(|line| {
                    let keycloak =
                        line.contains("ARARA_KEYCLOAK_") || line.trim() == r#"value: "loja""#;
                    line.replace("loja", if keycloak { name } else { &dns })
                })
                .collect::<String>()
        } else {
            original.to_owned()
        };
        fs::write(dir.join(file), content)?;
    }
    Ok(())
}
