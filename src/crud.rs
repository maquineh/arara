//! Registro e execução das APIs geradas por `arara generate crud`.
//!
//! Cada recurso associa uma entrada validada a um modelo com chave `id` gerada.
//! O mesmo registro monta o roteador, a especificação e as migrations aditivas.
use crate::{
    App, Router,
    cache::RedisCache,
    keycloak::Keycloak,
    openapi::{self, Resource},
    orm::{self, Database, Model, automigrate::Plan},
    validation::Validate,
};
use serde::{Serialize, de::DeserializeOwned};
use std::{env, future::Future, net::SocketAddr, pin::Pin};

mod routes;

/// Contrato do modelo. Campos de controle como `id` ficam fora do DTO.
pub trait Crud: Model + Serialize {
    type Input: DeserializeOwned + Validate + Send + 'static;
    const RESOURCE: Resource;
    fn from_input(id: i64, input: Self::Input) -> Self;
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Migration<'a> = Pin<Box<dyn Future<Output = orm::Result<Plan>> + Send + 'a>>;

struct Registration {
    spec: Resource,
    router: fn() -> Router,
    migration: fn(&Database, bool) -> Migration<'_>,
}

fn migration<M: Model>(db: &Database, apply: bool) -> Migration<'_> {
    Box::pin(async move {
        if apply {
            db.auto_migrate::<M>().await
        } else {
            db.plan_migration::<M>().await
        }
    })
}

/// Registro de recursos da aplicação. O título também separa as chaves de cache.
#[must_use]
pub struct Application {
    title: String,
    resources: Vec<Registration>,
}

impl Application {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            resources: vec![],
        }
    }

    /// Registra as cinco operações, a descrição OpenAPI e a migration de um modelo.
    pub fn resource<M: Crud>(mut self) -> Self {
        self.resources.push(Registration {
            spec: M::RESOURCE,
            router: routes::router::<M>,
            migration: migration::<M>,
        });
        self
    }

    /// Integra um CRUD protegido a outras rotas e filtros do framework.
    pub fn into_app(self, db: Database, auth: Keycloak, cache: Option<RedisCache>) -> App {
        self.assemble(db, Some(auth), cache)
    }

    fn assemble(self, db: Database, auth: Option<Keycloak>, cache: Option<RedisCache>) -> App {
        let mut app = App::new().orm(db);
        let mut specs = vec![];
        for registration in self.resources {
            let router = routes::protect(
                (registration.router)(),
                &self.title,
                registration.spec.path,
                auth.clone(),
                cache.clone(),
            );
            app = app.merge(router);
            specs.push(registration.spec);
        }
        app.merge(openapi::router(&self.title, &specs, auth.is_some()))
    }

    /// Executa `plan`, `migrate` ou `serve`. Sem argumento, inicia o serviço.
    /// A inicialização nunca aplica DDL.
    pub async fn run(self, db: Database) -> Result<()> {
        let mut args = env::args().skip(1);
        let command = args.next().unwrap_or_else(|| "serve".into());
        if args.next().is_some() || !matches!(command.as_str(), "plan" | "migrate" | "serve") {
            return Err("use cargo run -- plan, migrate ou serve".into());
        }
        let mut pending = false;
        for item in &self.resources {
            let plan = (item.migration)(&db, command == "migrate").await?;
            if command == "serve" {
                if !plan.is_empty() {
                    return Err(format!(
                        "migration pendente em {}. Execute plan e migrate",
                        plan.table
                    )
                    .into());
                }
            } else {
                pending |= !plan.is_empty();
                for statement in plan.statements {
                    println!("{statement};");
                }
            }
        }
        if command != "serve" {
            if !pending {
                println!("Nenhuma alteração de esquema.");
            }
            return Ok(());
        }

        let bind: SocketAddr = match env::var("ARARA_BIND") {
            Ok(address) => address.parse()?,
            Err(env::VarError::NotPresent) => "127.0.0.1:3000".parse()?,
            Err(_) => return Err("ARARA_BIND inválido".into()),
        };
        let dev = env::var_os("ARARA_DEV_NO_AUTH");
        let auth = if local_mode(bind, dev.as_deref())? {
            eprintln!("Modo de desenvolvimento local. As rotas estão sem autenticação.");
            None
        } else {
            Some(Keycloak::from_env()?)
        };
        let cache = RedisCache::from_env().await?;
        let app = self.assemble(db, auth, cache);
        let listener = tokio::net::TcpListener::bind(bind).await?;
        println!("Swagger UI em http://{}/docs", listener.local_addr()?);
        axum::serve(listener, app.into_router()).await?;
        Ok(())
    }
}

fn local_mode(bind: SocketAddr, flag: Option<&std::ffi::OsStr>) -> Result<bool> {
    match flag {
        None => Ok(false),
        Some(s) if s == "0" => Ok(false),
        Some(s) if s == "1" && bind.ip().is_loopback() => Ok(true),
        Some(s) if s == "1" => Err("ARARA_DEV_NO_AUTH=1 exige endereço de loopback".into()),
        _ => Err("ARARA_DEV_NO_AUTH deve ser 0 ou 1".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_local_development_only() {
        for addr in ["127.0.0.1:3000", "[::1]:3000"] {
            let addr = addr.parse().unwrap();
            assert!(!local_mode(addr, None).unwrap());
            assert!(!local_mode(addr, Some("0".as_ref())).unwrap());
            assert!(local_mode(addr, Some("1".as_ref())).unwrap());
            assert!(local_mode(addr, Some("true".as_ref())).is_err());
        }
        for addr in ["0.0.0.0:3000", "[::]:3000", "10.1.2.3:80"] {
            assert!(local_mode(addr.parse().unwrap(), Some("1".as_ref())).is_err());
        }
    }
}
