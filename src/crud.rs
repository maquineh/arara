//! Registro e execução das APIs geradas por `arara generate crud`.
//!
//! Cada recurso associa uma entrada validada a um modelo com chave `id` gerada.
//! O mesmo registro monta o roteador, a especificação e as migrations aditivas.
use crate::{
    App, Router,
    cache::RedisCache,
    cron::Scheduler,
    events::EventBus,
    keycloak::Keycloak,
    openapi::{self, Resource},
    orm::{self, Database, Model, automigrate::Plan},
    validation::Validate,
};
use serde::{Serialize, de::DeserializeOwned};
use std::{env, future::Future, net::SocketAddr, pin::Pin};

use crate::{
    rate_limit::RateLimiter,
    realtime::EventHub,
    tenant::{Tenant, Tenants},
};
use std::sync::Arc;
mod access;
mod operations;
#[cfg(feature = "platform")]
mod platform;
mod routes;
mod service;
use access::Runtime;
pub use service::CrudService;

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
    router: fn(Arc<Runtime>) -> Router,
    migration: for<'a> fn(&'a Database, &'a Tenant, bool) -> Migration<'a>,
}

fn migration<'a, M: Model>(db: &'a Database, tenant: &'a Tenant, apply: bool) -> Migration<'a> {
    Box::pin(async move {
        if let Some(schema) = tenant.schema() {
            let db = db.schema(schema)?;
            return if apply {
                db.auto_migrate::<M>().await
            } else {
                db.plan_migration::<M>().await
            };
        }
        if apply {
            db.auto_migrate::<M>().await
        } else {
            db.plan_migration::<M>().await
        }
    })
}

/// Opções para integrar o CRUD em uma aplicação existente.
#[derive(Default)]
pub struct Options {
    pub tenants: Tenants,
    pub limiter: Option<RateLimiter>,
    pub hub: EventHub,
}

impl Options {
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            tenants: Tenants::from_env()?,
            limiter: RateLimiter::from_env()?,
            hub: EventHub::from_env()?,
        })
    }
}

type Configure = Box<dyn FnOnce(&Scheduler) -> Result<()> + Send>;

/// Registro de recursos da aplicação. O título também separa as chaves de cache.
#[must_use]
pub struct Application {
    title: String,
    resources: Vec<Registration>,
    base: App,
    tasks: Vec<Configure>,
}

impl Application {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            resources: vec![],
            base: App::new(),
            tasks: vec![],
        }
    }

    /// Reutiliza serviços e rotas personalizadas com os comandos de CLI.
    /// Proteja os controllers próprios explicitamente. Os papéis de recurso se
    /// aplicam somente aos endpoints que o Arara registra em `resource`.
    pub fn with_app(mut self, app: App) -> Self {
        self.base = app;
        self
    }

    /// Configura o agendador apenas em `serve`. Não cria tarefas em `plan` ou `migrate`.
    pub fn schedule(
        mut self,
        configure: impl FnOnce(&Scheduler) -> Result<()> + Send + 'static,
    ) -> Self {
        self.tasks.push(Box::new(configure));
        self
    }

    /// Registra as cinco operações, a descrição OpenAPI e a migration de um modelo.
    pub fn resource<M: Crud>(mut self) -> Self {
        self.resources.push(Registration {
            spec: M::RESOURCE,
            router: routes::controller::<M>,
            migration: migration::<M>,
        });
        self
    }

    /// Integra um CRUD protegido a outras rotas e filtros do framework.
    pub fn into_app(self, db: Database, auth: Keycloak, cache: Option<RedisCache>) -> App {
        self.into_app_with(db, auth, cache, Options::default())
    }

    /// Integra schema por tenant, cotas e eventos a uma aplicação própria.
    pub fn into_app_with(
        self,
        db: Database,
        auth: Keycloak,
        cache: Option<RedisCache>,
        options: Options,
    ) -> App {
        self.assemble(db, Some(auth), cache, options, None).0
    }

    fn assemble(
        self,
        db: Database,
        auth: Option<Keycloak>,
        cache: Option<RedisCache>,
        options: Options,
        bus: Option<EventBus>,
    ) -> (App, Router, Vec<Resource>) {
        let mut app = self.base.service(options.hub.clone());
        if !options.tenants.enabled() {
            app = app.orm(db.clone());
        }
        let mut specs = vec![];
        let runtime = Arc::new(Runtime {
            title: self.title,
            db,
            auth,
            cache,
            tenants: options.tenants,
            limiter: options.limiter,
            bus,
            hub: options.hub,
            tickets: Default::default(),
        });
        let mut controllers = Router::new();
        for registration in self.resources {
            controllers = controllers.merge((registration.router)(runtime.clone()));
            specs.push(registration.spec);
        }
        let app = app.merge(controllers.clone()).merge(openapi::crud_router(
            &runtime.title,
            &specs,
            runtime.auth.is_some(),
            runtime.tenants.enabled(),
            runtime.limiter.is_some(),
        ));
        (app, controllers, specs)
    }

    /// Exporta o contrato para stdout antes de iniciar pools, scheduler ou Vault.
    /// Retorna false para outros comandos da aplicação.
    pub fn export_from_args(&self) -> Result<bool> {
        let mut args = env::args().skip(1);
        if args.next().as_deref() != Some("export") {
            return Ok(false);
        }
        let specs: Vec<_> = self.resources.iter().map(|r| r.spec).collect();
        match (args.next().as_deref(), args.next()) {
            (Some("openapi"), None) => {
                let protected =
                    !local_mode(bind_address()?, env::var_os("ARARA_DEV_NO_AUTH").as_deref())?;
                let tenants = Tenants::from_env()?.enabled();
                if tenants && !protected {
                    return Err("ARARA_TENANTS exige autenticação Keycloak".into());
                }
                let spec = openapi::crud_document(
                    &self.title,
                    &specs,
                    protected,
                    tenants,
                    env::var_os("ARARA_RATE_LIMIT").is_some(),
                );
                println!("{}", serde_json::to_string_pretty(&spec)?);
            }
            #[cfg(feature = "graphql")]
            (Some("graphql"), None) => print!("{}", crate::graphql::crud_sdl(&specs)?),
            #[cfg(not(feature = "graphql"))]
            (Some("graphql"), None) => {
                return Err("export graphql exige a feature platform na aplicação gerada".into());
            }
            _ => return Err("use export openapi ou export graphql".into()),
        }
        Ok(true)
    }

    /// Executa `plan`, `migrate` ou `serve`. Sem argumento, inicia o serviço.
    /// O comando serve nunca altera o esquema do PostgreSQL ou Oracle.
    pub async fn run(self, db: Database) -> Result<()> {
        let mut args = env::args().skip(1);
        let command = args.next().unwrap_or_else(|| "serve".into());
        if args.next().is_some() || !matches!(command.as_str(), "plan" | "migrate" | "serve") {
            return Err("use cargo run -- plan, migrate ou serve".into());
        }
        let mut pending = false;
        let tenants = Tenants::from_env()?;
        let mut targets: Vec<_> = tenants.iter().cloned().collect();
        if targets.is_empty() {
            targets.push(Tenant::single());
        }
        #[cfg(feature = "platform")]
        let storage = platform::Storage::new(&db, &targets)?;
        #[cfg(not(feature = "platform"))]
        if flag("ARARA_AUDIT")?
            || flag("ARARA_OUTBOX")?
            || flag("ARARA_SAGA_SQL")?
            || flag("ARARA_EVENT_STORE")?
            || (command == "serve"
                && (flag("ARARA_PORTAL")?
                    || flag("ARARA_GRAPHQL")?
                    || [
                        "ARARA_FLAGS",
                        "ARARA_GATEWAY_ROUTES",
                        "ARARA_GRPC_BIND",
                        "ARARA_DURABLE_BACKEND",
                        "ARARA_SAGA_PATH",
                    ]
                    .iter()
                    .any(|key| env::var_os(key).is_some())))
        {
            return Err("ative a feature platform para usar as integrações da plataforma".into());
        }
        for tenant in targets {
            for item in &self.resources {
                let plan = (item.migration)(&db, &tenant, command == "migrate").await?;
                pending |= check_plan(&command, plan)?;
            }
        }
        #[cfg(feature = "platform")]
        {
            pending |= storage.prepare(&command).await?;
        }
        if command != "serve" {
            if !pending {
                println!("Nenhuma alteração de esquema.");
            }
            return Ok(());
        }

        let bind = bind_address()?;
        let dev = env::var_os("ARARA_DEV_NO_AUTH");
        let auth = if local_mode(bind, dev.as_deref())? {
            if tenants.enabled() {
                return Err("ARARA_TENANTS exige autenticação Keycloak".into());
            }
            eprintln!("Modo de desenvolvimento local. As rotas estão sem autenticação.");
            None
        } else {
            Some(Keycloak::from_env()?)
        };
        self.serve(
            db,
            auth,
            tenants,
            bind,
            #[cfg(feature = "platform")]
            storage,
        )
        .await
    }
}

fn check_plan(command: &str, plan: Plan) -> Result<bool> {
    if plan.is_empty() {
        return Ok(false);
    }
    if command == "serve" {
        return Err(format!(
            "migration pendente em {}. Execute plan e migrate",
            plan.table
        )
        .into());
    }
    for statement in plan.statements {
        println!("{statement};");
    }
    Ok(true)
}

fn flag(name: &str) -> Result<bool> {
    match env::var(name).as_deref() {
        Err(env::VarError::NotPresent) | Ok("0") => Ok(false),
        Ok("1") => Ok(true),
        _ => Err(format!("{name} deve ser 0 ou 1").into()),
    }
}

fn bind_address() -> Result<SocketAddr> {
    Ok(match env::var("ARARA_BIND") {
        Ok(address) => address.parse()?,
        Err(env::VarError::NotPresent) => "127.0.0.1:3000".parse()?,
        Err(_) => return Err("ARARA_BIND inválido".into()),
    })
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
