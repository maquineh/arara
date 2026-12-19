//! Executa o supervisor como subprocesso com um pequeno servidor Rust sem dependências.
use std::process::Command;

#[test]
fn dev_help_and_invalid_flags() {
    let help = Command::new(env!("CARGO_BIN_EXE_arara"))
        .args(["dev", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout).unwrap();
    for option in ["--watch", "--debounce-ms", "--bin"] {
        assert!(text.contains(option));
    }
    for args in [
        vec!["--debounce-ms", "0"],
        vec!["--debounce-ms", "10001"],
        vec!["--watch"],
        vec!["--bin", "a", "--bin", "b"],
        vec!["--unknown", "x"],
    ] {
        let invalid = Command::new(env!("CARGO_BIN_EXE_arara"))
            .arg("dev")
            .args(args)
            .output()
            .unwrap();
        assert!(!invalid.status.success());
    }
}

#[cfg(unix)]
mod unix {
    use std::{
        fs,
        io::Read,
        net::{SocketAddr, TcpStream},
        path::PathBuf,
        process::{Child, Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    struct Watcher {
        dir: PathBuf,
        child: Child,
    }

    fn interrupt(child: &Child) {
        let _ = Command::new("kill")
            .arg("-INT")
            .arg(child.id().to_string())
            .status();
    }

    fn wait_for(condition: impl Fn() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(start.elapsed() < Duration::from_secs(30), "tempo esgotado");
            thread::sleep(Duration::from_millis(50));
        }
    }

    impl Watcher {
        fn start() -> Self {
            let dir = std::env::temp_dir().join(format!("arara-dev-{}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            fs::create_dir_all(dir.join("src/api")).unwrap();
            fs::create_dir(dir.join("views")).unwrap();
            fs::write(
                dir.join("Cargo.toml"),
                "[workspace]\n[package]\nname='devprobe'\nversion='0.1.0'\nedition='2024'",
            )
            .unwrap();
            fs::write(
                dir.join("src/main.rs"),
                r#"
use std::{io::Write, net::TcpListener};
mod api;
fn main() {
    assert_eq!(std::env::args().nth(1).as_deref(), Some("serve"));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open("starts").unwrap();
    writeln!(file, "{}", listener.local_addr().unwrap()).unwrap();
    for conn in listener.incoming() {
        let _ = conn.unwrap().write_all(api::MESSAGE.as_bytes());
    }
}
"#,
            )
            .unwrap();
            fs::write(
                dir.join("src/api/mod.rs"),
                "pub const MESSAGE: &str = \"um\";",
            )
            .unwrap();
            let child = Command::new(env!("CARGO_BIN_EXE_arara"))
                .args([
                    "dev",
                    "--bin",
                    "devprobe",
                    "--debounce-ms",
                    "150",
                    "--watch",
                    "views",
                ])
                .env("CARGO_NET_OFFLINE", "true")
                .env("CARGO_TARGET_DIR", dir.join("other-target"))
                .current_dir(&dir)
                .stderr(Stdio::from(fs::File::create(dir.join("log")).unwrap()))
                .spawn()
                .unwrap();
            Self { dir, child }
        }

        fn runs(&self) -> Vec<SocketAddr> {
            fs::read_to_string(self.dir.join("starts"))
                .unwrap_or_default()
                .lines()
                .filter_map(|addr| addr.parse().ok())
                .collect()
        }

        fn log(&self) -> String {
            String::from_utf8_lossy(&fs::read(self.dir.join("log")).unwrap()).into_owned()
        }

        fn verify(&self, n: usize, expected: &str) -> SocketAddr {
            wait_for(|| self.runs().len() >= n);
            let addresses = self.runs();
            assert_eq!(addresses.len(), n);
            let addr = addresses[n - 1];
            let mut socket = TcpStream::connect(addr).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut body = String::new();
            socket.read_to_string(&mut body).unwrap();
            assert_eq!(body, expected);
            addr
        }
    }

    impl Drop for Watcher {
        fn drop(&mut self) {
            if self.child.try_wait().is_ok_and(|result| result.is_none()) {
                interrupt(&self.child);
                let _ = self.child.wait();
            }
            if thread::panicking() {
                eprintln!("{}", self.log());
            }
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn retains_running_server_on_error_recovers_and_stops_on_sigint() {
        let mut watch = Watcher::start();
        let first = watch.verify(1, "um");
        let module = watch.dir.join("src/api/mod.rs");
        fs::write(&module, "compile_error!(\"falha controlada\");").unwrap();
        wait_for(|| watch.log().contains("compilação falhou"));
        assert_eq!(watch.verify(1, "um"), first);
        fs::write(&module, "pub const MESSAGE: &str = \"dois\";").unwrap();
        let second = watch.verify(2, "dois");
        if first != second {
            assert!(TcpStream::connect(first).is_err());
        }
        fs::write(watch.dir.join("views/home.html"), "nova página").unwrap();
        let last = watch.verify(3, "dois");
        interrupt(&watch.child);
        assert!(watch.child.wait().unwrap().success());
        assert!(TcpStream::connect(last).is_err());
    }
}
