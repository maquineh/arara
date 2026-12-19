//! Estoque por produto com modelos de escrita e leitura separados.
//! Execute em um PostgreSQL de teste. Roteiro em docs/cqrs.md.
use arara::{
    cqrs::{Aggregate, Error, EventStore, Projection, Record, Result},
    db::Postgres,
    orm::Database,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default)]
struct Estoque {
    saldo: u64,
}

enum Comando {
    Receber(u32),
    Reservar(u32),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "tipo", rename_all = "snake_case")]
enum Fato {
    Entrada { quantidade: u32 },
    Reserva { quantidade: u32 },
}

impl Aggregate for Estoque {
    type Command = Comando;
    type Event = Fato;

    fn decide(&self, comando: Comando) -> Result<Vec<Fato>> {
        match comando {
            Comando::Receber(0) | Comando::Reservar(0) => Err(Error::Rejected("quantidade zero")),
            Comando::Receber(quantidade) => Ok(vec![Fato::Entrada { quantidade }]),
            Comando::Reservar(quantidade) if u64::from(quantidade) <= self.saldo => {
                Ok(vec![Fato::Reserva { quantidade }])
            }
            Comando::Reservar(_) => Err(Error::Rejected("saldo insuficiente")),
        }
    }

    fn apply(&mut self, fato: &Fato) -> Result<()> {
        self.saldo = match *fato {
            Fato::Entrada { quantidade } => self.saldo.checked_add(quantidade.into()),
            Fato::Reserva { quantidade } => self.saldo.checked_sub(quantidade.into()),
        }
        .ok_or(Error::Inconsistent)?;
        Ok(())
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Resumo {
    recebidas: u64,
    reservadas: u64,
}

impl Projection for Resumo {
    const NAME: &'static str = "resumo-v1";
    type Event = Fato;

    fn update(&mut self, registro: &Record<Fato>) -> Result<()> {
        let (campo, quantidade) = match registro.event {
            Fato::Entrada { quantidade } => (&mut self.recebidas, quantidade),
            Fato::Reserva { quantidade } => (&mut self.reservadas, quantidade),
        };
        *campo = campo
            .checked_add(quantidade.into())
            .ok_or(Error::Inconsistent)?;
        Ok(())
    }
}

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let db = Database::from_postgres(Postgres::from_env().await?);
    let store = EventStore::new(db, "loja", None)?;
    let produto = "produto-42";
    let mut args = std::env::args().skip(1);
    let op = args.next().unwrap_or_else(|| "plan".into());
    match op.as_str() {
        "plan" | "migrate" => {
            let plan = if op == "plan" {
                store.plan().await?
            } else {
                store.migrate().await?
            };
            for sql in plan.statements {
                println!("{sql};");
            }
        }
        "entrada" | "reserva" => {
            let versao = args.next().ok_or("informe a versão esperada")?.parse()?;
            let quantidade = args.next().ok_or("informe a quantidade")?.parse()?;
            let comando = if op == "entrada" {
                Comando::Receber(quantidade)
            } else {
                Comando::Reservar(quantidade)
            };
            let estado = store.execute::<Estoque>(produto, versao, comando).await?;
            println!("Versão {}. Saldo {}", estado.version, estado.state.saldo);
        }
        "projetar" => println!("{:?}", store.project::<Resumo>(produto).await?),
        "reconstruir" => println!("{:?}", store.rebuild::<Resumo>(produto).await?),
        "consulta" => println!("{:?}", store.query::<Resumo>(produto).await?),
        "historico" => {
            let mut cursor = 0;
            loop {
                let pagina = store.read::<Fato>(produto, cursor, 32).await?;
                if pagina.is_empty() {
                    break;
                }
                for registro in pagina {
                    println!("{} {:?}", registro.version, registro.event);
                    cursor = registro.version;
                }
            }
        }
        _ => {
            return Err(
                "use plan, migrate, entrada, reserva, projetar, consulta, reconstruir ou historico"
                    .into(),
            );
        }
    }
    Ok(())
}
