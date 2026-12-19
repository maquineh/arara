//! Gerador de projetos e recursos CRUD. Não abre conexões com o banco.
#![forbid(unsafe_code)]

mod dev;
mod generate;
mod project;
mod schema;
mod sdk;

use std::{env, process::ExitCode};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const HELP: &str = "Arara CLI

  arara new <diretório> [--db postgres|oracle] [--arara-path <raiz-do-arara> | --git | --registry]
  arara dev [--bin <nome>] [--watch <caminho>]... [--debounce-ms <100..10000>]
  arara sdk openapi --input openapi.json --out sdk.ts
  arara sdk graphql --input schema.graphql --out graphql.ts
  arara generate crud <recurso> <campo:tipo[:min=N][:max=N]>... [--table <tabela>]

O banco padrão é postgres. Use nomes em snake_case e tipos string, email, i64 ou bool.
O id é gerado pelo banco. A tabela e a rota usam o nome do recurso seguido de s,
exceto quando você indicar --table.

Exemplo
  arara new loja
  cd loja
  arara generate crud produto nome:string:max=120 preco:i64:min=0 ativo:bool
  cargo run -- plan";

fn run() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.as_slice() {
        [] => println!("{HELP}"),
        [v] if v == "-V" || v == "--version" => println!("arara {}", env!("CARGO_PKG_VERSION")),
        _ if args.iter().any(|a| a == "-h" || a == "--help") => println!("{HELP}"),
        [cmd, flags @ ..] if cmd == "dev" => dev::run(flags)?,
        [cmd, flags @ ..] if cmd == "sdk" => sdk::run(flags)?,
        [cmd, path, flags @ ..] if cmd == "new" => project::create(path, flags)?,
        [cmd, what, module, fields @ ..] if cmd == "generate" && what == "crud" => {
            generate::add(module, fields)?;
        }
        _ => return Err(HELP.into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("arara: {err}");
            ExitCode::FAILURE
        }
    }
}
