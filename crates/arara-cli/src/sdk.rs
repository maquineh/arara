//! Geração offline de um módulo TypeScript autônomo por contrato.
mod graphql;
mod openapi;

use crate::Result;
use std::{
    fs::File,
    io::{Read, Write},
};

const HELP: &str = "use arara sdk openapi|graphql --input <contrato> --out <arquivo.ts>";
const INPUT_LIMIT: u64 = 2 * 1024 * 1024;
const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;
const TRANSPORT: &str = include_str!("sdk/transport.ts.in");

pub fn run(args: &[String]) -> Result<()> {
    let (kind, flags) = args.split_first().ok_or(HELP)?;
    let (mut input, mut out) = (None, None);
    for pair in flags.chunks(2) {
        match pair {
            [key, file] if key == "--input" && input.is_none() => input = Some(file),
            [key, file] if key == "--out" && out.is_none() => out = Some(file),
            _ => return Err(HELP.into()),
        }
    }
    let out = out.filter(|path| path.ends_with(".ts")).ok_or(HELP)?;
    let mut source = String::new();
    File::open(input.ok_or(HELP)?)?
        .take(INPUT_LIMIT + 1)
        .read_to_string(&mut source)?;
    if source.len() > INPUT_LIMIT as usize {
        return Err("contrato excede 2 MiB".into());
    }
    let code = match kind.as_str() {
        "openapi" => openapi::generate(&source)?,
        "graphql" => graphql::generate(&source)?,
        _ => return Err(HELP.into()),
    };
    check_size(&code)?;
    File::create_new(out)?.write_all(code.as_bytes())?;
    println!("SDK TypeScript criado em {out}");
    Ok(())
}

fn check_size(code: &str) -> Result<()> {
    if code.len() > OUTPUT_LIMIT {
        return Err("SDK excede 8 MiB".into());
    }
    Ok(())
}

// Todas as strings fornecidas pelo contrato são literais, inclusive nomes
// de propriedades. Nunca inserir conteúdo externo em um template literal.
fn quote(name: &str) -> String {
    serde_json::Value::String(name.into()).to_string()
}

fn check_method(name: &str) -> Result<()> {
    if name.is_empty() || matches!(name, "__proto__" | "then" | "constructor" | "prototype") {
        return Err(format!("nome de operação vazio ou reservado: {name}").into());
    }
    Ok(())
}
