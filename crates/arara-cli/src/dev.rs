//! Recompila a aplicação e troca o processo somente após um build bem-sucedido.
use crate::Result;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant, SystemTime},
};

static STOP: AtomicBool = AtomicBool::new(false);
const INTERVAL: Duration = Duration::from_millis(100);

struct Options {
    bin: Option<String>,
    roots: Vec<PathBuf>,
    debounce: Duration,
}

impl Options {
    fn parse(flags: &[String]) -> Result<Self> {
        let mut bin = None;
        let mut debounce = None;
        let mut roots = vec![
            PathBuf::from("src"),
            "Cargo.toml".into(),
            "build.rs".into(),
            ".cargo/config.toml".into(),
        ];
        let mut args = flags.iter();
        while let Some(flag) = args.next() {
            let value = args
                .next()
                .filter(|s| !s.is_empty() && !s.starts_with('-'))
                .ok_or_else(|| format!("informe o valor de {flag}"))?;
            match flag.as_str() {
                "--bin" if bin.is_none() => bin = Some(value.clone()),
                "--watch" => {
                    let path = fs::canonicalize(value)
                        .map_err(|e| format!("não foi possível observar {value}: {e}"))?;
                    if path.components().any(|c| c.as_os_str() == "target") {
                        return Err("escolha um caminho fora de target".into());
                    }
                    roots.push(path);
                }
                "--debounce-ms" if debounce.is_none() => {
                    let ms = value
                        .parse()
                        .ok()
                        .filter(|n| (100..=10_000).contains(n))
                        .ok_or("--debounce-ms deve estar entre 100 e 10000")?;
                    debounce = Some(Duration::from_millis(ms));
                }
                _ => return Err(format!("opção inválida ou repetida: {flag}").into()),
            }
        }
        Ok(Self {
            bin,
            roots,
            debounce: debounce.unwrap_or(Duration::from_millis(350)),
        })
    }

    fn snapshot(&self) -> io::Result<Snapshot> {
        let mut files = Snapshot::new();
        for root in &self.roots {
            scan(root, &mut files)?;
        }
        Ok(files)
    }
}

// A consulta periódica também funciona em volumes sem notificações de arquivo.
// Caminhos entram na comparação para detectar criação, remoção e renomeação.
type Snapshot = BTreeMap<PathBuf, (SystemTime, u64)>;

fn scan(path: &Path, files: &mut Snapshot) -> io::Result<()> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if meta.is_file() {
        files.insert(path.to_owned(), (meta.modified()?, meta.len()));
    } else if meta.is_dir() && !path.join(".rustc_info.json").is_file() {
        for entry in path.read_dir()? {
            let entry = entry?;
            if !matches!(
                entry.file_name().to_str(),
                Some(".git" | "target" | "node_modules" | ".arara-next")
            ) {
                scan(&entry.path(), files)?;
            }
        }
    }
    Ok(())
}

// Não suponha target/debug/<projeto>. O caminho pode vir de CARGO_TARGET_DIR,
// de .cargo/config.toml ou de um workspace com vários executáveis.
fn executable(reader: impl BufRead) -> io::Result<Vec<PathBuf>> {
    let mut bins = vec![];
    for line in reader.lines() {
        let msg: Value = serde_json::from_str(&line?)?;
        if msg["reason"] == "compiler-artifact"
            && msg["target"]["kind"][0] == "bin"
            && let Some(path) = msg["executable"].as_str()
        {
            bins.push(path.into());
        }
    }
    Ok(bins)
}

fn build(options: &Options) -> Result<Option<PathBuf>> {
    eprintln!("arara dev: compilando");
    let mut cmd = Command::new("cargo");
    cmd.args(["build", "--message-format=json-render-diagnostics"]);
    if let Some(name) = &options.bin {
        cmd.arg("--bin").arg(name);
    } else {
        cmd.arg("--bins");
    }
    let mut cargo = cmd.stdout(Stdio::piped()).spawn()?;
    let output = cargo.stdout.take().expect("saída do Cargo canalizada");
    // Drene stdout em paralelo para a CLI poder interromper uma compilação.
    let messages = thread::spawn(move || executable(BufReader::new(output)));
    let status = loop {
        if let Some(status) = cargo.try_wait()? {
            break status;
        }
        if STOP.load(Ordering::Relaxed) {
            let _ = cargo.kill();
            cargo.wait()?;
            return Ok(None);
        }
        thread::sleep(INTERVAL);
    };
    let bins = messages.join().map_err(|_| "falha ao ler saída do Cargo")?;
    if !status.success() {
        eprintln!("arara dev: compilação falhou. Salve uma alteração para tentar novamente.");
        return Ok(None);
    }
    match bins?.as_slice() {
        [bin] => Ok(Some(bin.clone())),
        [] => Err("o Cargo não produziu um executável".into()),
        _ => Err("mais de um executável. Selecione um com arara dev --bin <nome>".into()),
    }
}

struct Server {
    child: Child,
    #[cfg(windows)]
    copy: PathBuf,
}

impl Server {
    fn start(path: &Path) -> io::Result<Self> {
        // O Windows bloqueia o arquivo em execução. Inicie uma cópia para
        // que o Cargo consiga substituir o original no próximo build.
        #[cfg(windows)]
        let copy = {
            let dir = path.with_file_name(format!(".arara-dev-{}", std::process::id()));
            fs::create_dir(&dir)?;
            let file = dir.join("server.exe");
            if let Err(e) = fs::copy(path, &file) {
                let _ = fs::remove_file(&file);
                let _ = fs::remove_dir(dir);
                return Err(e);
            }
            file
        };
        #[cfg(windows)]
        let path = copy.as_path();
        let child = Command::new(path).arg("serve").spawn();
        #[cfg(windows)]
        if child.is_err() {
            let _ = fs::remove_file(&copy);
            let _ = fs::remove_dir(copy.parent().unwrap());
        }
        let child = child?;
        eprintln!("arara dev: servidor iniciado (PID {})", child.id());
        Ok(Self {
            child,
            #[cfg(windows)]
            copy,
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        #[cfg(windows)]
        {
            let _ = fs::remove_file(&self.copy);
            let _ = fs::remove_dir(self.copy.parent().unwrap());
        }
    }
}

pub fn run(flags: &[String]) -> Result<()> {
    let options = Options::parse(flags)?;
    if !Path::new("Cargo.toml").is_file() {
        return Err("execute arara dev na pasta com o Cargo.toml da aplicação".into());
    }
    ctrlc::set_handler(|| STOP.store(true, Ordering::Relaxed))?;
    let mut server: Option<Server> = None;
    let mut last = options.snapshot()?;
    let mut next = Some(Instant::now());
    eprintln!("arara dev: monitorando o projeto. Ctrl+C para encerrar.");
    while !STOP.load(Ordering::Relaxed) {
        if let Some(current) = server.as_mut()
            && let Some(status) = current.child.try_wait()?
        {
            eprintln!("arara dev: servidor encerrado ({status}). Aguardando uma alteração.");
            server = None;
        }
        let now = options.snapshot()?;
        if now != last {
            last = now;
            next = Some(Instant::now() + options.debounce);
        }
        if next.is_some_and(|t| t <= Instant::now()) {
            next = None;
            if let Some(bin) = build(&options)?
                && !STOP.load(Ordering::Relaxed)
                && options.snapshot()? == last
            {
                drop(server.take());
                server = Some(Server::start(&bin)?);
            }
        }
        thread::sleep(INTERVAL);
    }
    Ok(())
}
