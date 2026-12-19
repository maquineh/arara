//! Exemplo executável do bootstrap síncrono. Nunca imprime os valores.
#![forbid(unsafe_code)]
use arara::vault::{ALLOWED_KEYS, bootstrap_sync};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    bootstrap_sync()?;
    let count = ALLOWED_KEYS
        .iter()
        .filter(|key| std::env::var_os(key).is_some())
        .count();
    println!("Variáveis de serviço disponíveis = {count}");
    Ok(())
}
