use crate::{Result, generate, schema::identifier};
use std::{fs, path::Path};

const GIT: &str = r#"git = "https://github.com/maquineh/arara.git", tag = "v0.5.0""#;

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
        return Ok(GIT.to_string());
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
    let mut git = false;
    let mut args = flags.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--db" if db.is_none() => db = Some(args.next().ok_or("indique o banco")?.as_str()),
            "--arara-path" if path.is_none() && !git => {
                path = Some(Path::new(args.next().ok_or("indique o caminho do Arara")?))
            }
            "--git" if !git && path.is_none() => git = true,
            _ => return Err(format!("opção inválida ou repetida: {arg}").into()),
        }
    }
    let db = db.unwrap_or("postgres");
    let (provider, variables) = match db {
        "postgres" => (
            "Postgres",
            "# ARARA_POSTGRES_URL='postgresql://usuario:senha@db.example.org:5432/loja?sslmode=require'\n# ARARA_POSTGRES_CA=/etc/arara/ca.pem",
        ),
        "oracle" => (
            "Oracle",
            "# ARARA_ORACLE_DSN=tcps://db.example.org:2484/APP_PDB\n# ARARA_ORACLE_USER=\n# ARARA_ORACLE_PASSWORD=\n# TNS_ADMIN=/etc/arara/oracle",
        ),
        _ => return Err("use postgres ou oracle".into()),
    };
    let source = if git { GIT.into() } else { dependency(path)? };
    let cargo = format!(
        r#"[workspace]

[package]
name = "{name}"
version = "0.1.0"
edition = "2024"
rust-version = "1.88"
publish = false

[dependencies]
arara = {{ {source}, default-features = false, features = ["crud", "{db}"] }}
serde = {{ version = "1", features = ["derive"] }}
tokio = {{ version = "1", features = ["macros", "rt-multi-thread"] }}
"#
    );
    let main = include_str!("../templates/main.rs.in")
        .replace("@APP@", name)
        .replace("@DB@", db)
        .replace("@PROVIDER@", provider);
    let config = include_str!("../templates/env.in")
        .replace("@APP@", name)
        .replace("@CONNECTION@", variables);
    let readme = include_str!("../templates/README.md.in")
        .replace("@APP@", name)
        .replace("@PROVIDER@", provider);

    // A criação exclusiva do diretório impede mesclar um projeto com arquivos anteriores.
    fs::create_dir(dir).map_err(|e| format!("falha ao criar {directory}: {e}"))?;
    fs::create_dir(dir.join("src"))?;
    fs::create_dir(dir.join("src/api"))?;
    fs::write(dir.join("Cargo.toml"), cargo)?;
    fs::write(dir.join("src/main.rs"), main)?;
    fs::write(dir.join("src/api/mod.rs"), generate::registry(&[]))?;
    fs::write(dir.join(".env.example"), config)?;
    fs::write(
        dir.join(".gitignore"),
        "/target\n.env\n.env.*\n!.env.example\n",
    )?;
    fs::write(dir.join("README.md"), readme)?;
    println!("Aplicação criada em {directory} ({db}). Confira README.md e .env.example.");
    Ok(())
}
