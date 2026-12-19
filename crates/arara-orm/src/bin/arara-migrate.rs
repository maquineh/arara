//! Executa um plano de migrations versionado no sistema de arquivos.
//! O diretório pertence à implantação e só deve conter SQL revisado.
#![forbid(unsafe_code)]

use arara_orm::{
    Database, Dialect,
    migration::{Migration, Migrator, State},
};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "Uso: arara-migrate <postgres|oracle> <diretório> <status|up|down N>
Exemplo: arara-migrate postgres ./migrations up
Plano: <diretório>/<dialeto>/001_nome/{up,down}/001.sql
Use ARARA_MIGRATIONS_TABLE para personalizar o histórico.";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Debug, PartialEq)]
enum Action {
    Status,
    Up,
    Down(usize),
}

fn parse(args: &[String]) -> Result<(Dialect, PathBuf, Action)> {
    let [driver, root, rest @ ..] = args else {
        return Err(HELP.into());
    };
    let dialect = match driver.as_str() {
        "postgres" => Dialect::Postgres,
        "oracle" => Dialect::Oracle,
        _ => return Err(HELP.into()),
    };
    let action = match rest {
        [s] if s == "status" => Action::Status,
        [s] if s == "up" => Action::Up,
        [s, n] if s == "down" && n.bytes().all(|c| c.is_ascii_digit()) => {
            let steps = n.parse::<usize>().ok().filter(|&n| n > 0).ok_or(HELP)?;
            Action::Down(steps)
        }
        _ => return Err(HELP.into()),
    };
    if root.is_empty() {
        return Err(HELP.into());
    }
    Ok((dialect, PathBuf::from(root), action))
}

async fn connect(dialect: Dialect) -> Result<Database> {
    match dialect {
        #[cfg(feature = "postgres")]
        Dialect::Postgres => Ok(Database::from_postgres(
            arara_orm::db::Postgres::from_env().await?,
        )),
        #[cfg(not(feature = "postgres"))]
        Dialect::Postgres => Err("recompile arara-migrate com --features postgres".into()),
        #[cfg(feature = "oracle")]
        Dialect::Oracle => Ok(Database::from_oracle(
            arara_orm::db::Oracle::from_env().await?,
        )),
        #[cfg(not(feature = "oracle"))]
        Dialect::Oracle => Err("recompile arara-migrate com --features oracle".into()),
    }
}

struct Files {
    version: i64,
    name: String,
    up: Vec<String>,
    down: Vec<String>,
}

// A ordem de read_dir depende do sistema operacional. Ordene os nomes antes
// de validar a sequência numérica. Não siga links simbólicos no plano.
fn names(path: &Path) -> Result<Vec<String>> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return Err(format!("diretório ausente ou inválido: {}", path.display()).into());
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(path)? {
        let name = entry?
            .file_name()
            .into_string()
            .map_err(|_| "nome de arquivo fora de UTF-8")?;
        names.push(name);
    }
    if names.is_empty() {
        return Err(format!("diretório vazio: {}", path.display()).into());
    }
    names.sort_unstable();
    Ok(names)
}

#[derive(Default)]
struct Sequence {
    width: Option<usize>,
    last: i64,
}

impl Sequence {
    fn take(&mut self, prefix: &str) -> Result<i64> {
        let width = self.width.get_or_insert(prefix.len());
        if prefix.len() < 3 || prefix.len() != *width || !prefix.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(
                "numeração inválida, use largura uniforme de pelo menos três dígitos".into(),
            );
        }
        let id = prefix.parse::<i64>()?;
        if id <= self.last {
            return Err(format!("número duplicado, invertido ou nulo: {prefix}").into());
        }
        self.last = id;
        Ok(id)
    }
}

fn scripts(path: &Path) -> Result<Vec<String>> {
    let mut order = Sequence::default();
    let mut out = Vec::new();
    for file in names(path)? {
        let p = path.join(&file);
        let number = file
            .strip_suffix(".sql")
            .ok_or("esperado um arquivo NNN.sql")?;
        order.take(number)?;
        if !fs::symlink_metadata(&p)?.is_file() {
            return Err(format!("esperado arquivo regular: {}", p.display()).into());
        }
        let sql = fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        out.push(sql);
    }
    Ok(out)
}

fn load(root: &Path, dialect: Dialect) -> Result<Vec<Files>> {
    let base = root.join(match dialect {
        Dialect::Postgres => "postgres",
        Dialect::Oracle => "oracle",
    });
    let mut seq = Sequence::default();
    let mut plan = Vec::new();
    for dir in names(&base)? {
        let (prefix, slug) = dir.split_once('_').ok_or("esperado diretório NNN_nome")?;
        let version = seq.take(prefix)?;
        if slug.is_empty()
            || !slug
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err(format!("nome de versão inválido: {dir}").into());
        }
        let path = base.join(&dir);
        if names(&path)? != ["down", "up"] {
            return Err(format!("{dir} deve conter apenas os diretórios up e down").into());
        }
        plan.push(Files {
            version,
            name: slug.into(),
            up: scripts(&path.join("up"))?,
            down: scripts(&path.join("down"))?,
        });
    }
    Ok(plan)
}

async fn run() -> Result<()> {
    let args = env::args_os()
        .skip(1)
        .map(|s| s.into_string().map_err(|_| "argumento fora de UTF-8"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if args == ["--help"] || args == ["-h"] {
        println!("{HELP}");
        return Ok(());
    }
    let (dialect, root, action) = parse(&args)?;
    let files = load(&root, dialect)?;
    let views: Vec<_> = files
        .iter()
        .map(|m| {
            (
                m.up.iter().map(String::as_str).collect::<Vec<_>>(),
                m.down.iter().map(String::as_str).collect::<Vec<_>>(),
            )
        })
        .collect();
    let plan: Vec<_> = files
        .iter()
        .zip(&views)
        .map(|(m, (up, down))| Migration::new(m.version, &m.name, up, down))
        .collect();
    let mut runner = Migrator::new(&plan)?;
    match env::var("ARARA_MIGRATIONS_TABLE") {
        Ok(name) => runner = runner.with_history(&name)?,
        Err(env::VarError::NotPresent) => {}
        Err(_) => return Err("ARARA_MIGRATIONS_TABLE fora de UTF-8".into()),
    }
    // Valide o plano inteiro antes da primeira operação no banco.
    let db = connect(dialect).await?;
    match action {
        Action::Status => {
            println!("versão\testado\tnome\tsha256");
            for item in runner.status(&db).await? {
                let state = match item.state {
                    State::Pending => "pending",
                    State::Applied => "applied",
                    State::DirtyUp => "dirty_up",
                    State::DirtyDown => "dirty_down",
                };
                println!(
                    "{}\t{state}\t{}\t{}",
                    item.version, item.name, item.checksum
                );
            }
        }
        Action::Up => println!("Versões aplicadas: {:?}", runner.up(&db).await?),
        Action::Down(n) => println!("Versões revertidas: {:?}", runner.down(&db, n).await?),
    }
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("arara-migrate: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn require_explicit_positive_down_count() {
        let options = |s: &str| parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>());
        assert_eq!(
            options("postgres ./migrations down 2").unwrap().2,
            Action::Down(2)
        );
        assert_eq!(
            options("oracle ./migrations up").unwrap().0,
            Dialect::Oracle
        );
        for args in [
            "postgres ./migrations down",
            "oracle . down -1",
            "oracle . down 0",
            "postgres . down +1",
            "postgres . up 2",
            "outro . status",
        ] {
            assert!(options(args).is_err());
        }
    }

    #[test]
    fn strict_sequence_rejects_duplicate_inversion_and_width_change() {
        let mut seq = Sequence::default();
        assert_eq!(seq.take("010").unwrap(), 10);
        for p in ["010", "007", "0200", "0x2", "abc"] {
            assert!(seq.take(p).is_err());
        }
    }

    #[test]
    fn plans_require_both_directions_and_preserve_statements() -> Result<()> {
        let tag = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let dir = env::temp_dir().join(format!("arara_migrations_{}_{tag}", std::process::id()));
        fs::create_dir(&dir)?;
        let base = dir.join("postgres/001_livros");
        let up = base.join("up");
        let down = base.join("down");
        fs::create_dir_all(&up)?;
        fs::write(up.join("002.sql"), "INSERT INTO x VALUES ('a;b')")?;
        fs::write(up.join("001.sql"), "CREATE TABLE x (s TEXT)")?;
        assert!(load(&dir, Dialect::Postgres).is_err());
        fs::create_dir(&down)?;
        assert!(load(&dir, Dialect::Postgres).is_err());
        fs::write(down.join("001.sql"), "DROP TABLE x")?;
        let plan = load(&dir, Dialect::Postgres)?;
        assert_eq!(
            plan[0].up,
            ["CREATE TABLE x (s TEXT)", "INSERT INTO x VALUES ('a;b')"]
        );
        assert_eq!(plan[0].down, ["DROP TABLE x"]);
        fs::create_dir(dir.join("postgres/001_outro"))?;
        assert!(load(&dir, Dialect::Postgres).is_err());
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
