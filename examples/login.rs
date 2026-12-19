//! cargo run --example login -- --demo
//! Sem --demo, usa provedores reais e exige configuração explícita.
mod support;
mod ui;
use arara::{
    App, Json, Router,
    auth::{Auth, AuthBuilder, GovBr, Provider, SqliteStore, User},
    axum::{Extension, routing::get},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use std::{env, error::Error};
use tokio::net::TcpListener;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
fn required(name: &str) -> Result<String> {
    env::var(name)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("configure {name}").into())
}
fn enabled(prefix: &str) -> bool {
    ["CLIENT_ID", "CLIENT_SECRET"]
        .iter()
        .any(|key| env::var_os(format!("{prefix}_{key}")).is_some())
}
async fn configured(origin: &str) -> Result<Auth> {
    let key: [u8; 32] = STANDARD
        .decode(required("ARARA_IDENTITY_KEY")?)
        .map_err(|_| "ARARA_IDENTITY_KEY precisa estar em Base64")?
        .try_into()
        .map_err(|_| "use 32 bytes aleatórios")?;
    let mut builder: AuthBuilder = match env::var("ARARA_STORE").as_deref().unwrap_or("sqlite") {
        "sqlite" => Auth::builder(
            origin,
            key,
            SqliteStore::open(env::var("ARARA_SQLITE_PATH").unwrap_or_else(|_| "arara.db".into()))?,
        ),
        #[cfg(feature = "postgres")]
        "postgres" => Auth::builder(origin, key, arara::db::Postgres::from_env().await?),
        #[cfg(feature = "oracle")]
        "oracle" => Auth::builder(origin, key, arara::db::Oracle::from_env().await?),
        _ => return Err("ARARA_STORE inválido ou feature do banco ausente".into()),
    };
    if enabled("GOOGLE") {
        builder = builder.provider(
            Provider::google(
                &required("GOOGLE_CLIENT_ID")?,
                &required("GOOGLE_CLIENT_SECRET")?,
            )
            .http_timeouts_from_env()?,
        );
    }
    if enabled("GITLAB") {
        builder = builder.provider(
            Provider::gitlab(
                &env::var("GITLAB_ISSUER").unwrap_or_else(|_| "https://gitlab.com".into()),
                &required("GITLAB_CLIENT_ID")?,
                &required("GITLAB_CLIENT_SECRET")?,
            )
            .http_timeouts_from_env()?,
        );
    }
    if enabled("GOVBR") {
        let env = match env::var("GOVBR_ENV").as_deref().unwrap_or("homologacao") {
            "homologacao" => GovBr::Homologacao,
            "producao" => GovBr::Producao,
            _ => return Err("GOVBR_ENV deve ser homologacao ou producao".into()),
        };
        if !origin.starts_with("https://") {
            return Err("use uma origem HTTPS cadastrada para gov.br".into());
        }
        let mut provider = Provider::govbr(
            env,
            &required("GOVBR_CLIENT_ID")?,
            &required("GOVBR_CLIENT_SECRET")?,
        );
        if let Ok(scopes) = env::var("GOVBR_SCOPES") {
            provider = provider.scopes(&scopes.split_ascii_whitespace().collect::<Vec<_>>());
        }
        builder = builder.provider(provider.http_timeouts_from_env()?);
    }
    if enabled("OIDC") {
        builder = builder.provider(
            Provider::oidc(
                "oidc",
                &required("OIDC_ISSUER")?,
                &required("OIDC_CLIENT_ID")?,
                &required("OIDC_CLIENT_SECRET")?,
            )
            .http_timeouts_from_env()?,
        );
    }
    #[cfg(feature = "openid2")]
    if env::var_os("OPENID2_ENDPOINT").is_some() {
        builder = builder.openid2(arara::auth::OpenId2::new(
            "legado",
            &required("OPENID2_ENDPOINT")?,
            &required("OPENID2_PREFIX")?,
        )?);
    }
    Ok(builder.build()?)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .init();
    let demo = match env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => false,
        [flag] if flag == "--demo" => true,
        _ => return Err("use cargo run --example login [-- --demo]".into()),
    };
    let origin = if demo {
        "http://127.0.0.1:3000".to_owned()
    } else {
        required("APP_ORIGIN")?
    };
    let listener = TcpListener::bind("127.0.0.1:3000").await?;
    let mut mocks = vec![];
    let auth = if demo {
        let mut builder = Auth::builder(&origin, rand::random(), SqliteStore::memory()?);
        for name in ["aurora", "rio"] {
            let mock = support::start(TcpListener::bind("127.0.0.1:0").await?, &origin, name).await;
            builder = builder.provider(Provider::oidc(name, &mock.issuer, "demo", "demo-secret"));
            mocks.push(mock);
        }
        builder.build()?
    } else {
        configured(&origin).await?
    };
    let private = Router::new().route(
        "/privado",
        get(|Extension(user): Extension<User>| async move {
            Json(json!({"user_id":user.user_id,"provider":user.provider}))
        }),
    );
    let app = App::new()
        .get("/health", || async { "ok" })
        .merge(ui::router(demo))
        .merge(auth.routes())
        .merge(auth.protect(private));
    println!("Arara disponível em {origin}");
    axum::serve(listener, app.into_router())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    drop(mocks);
    Ok(())
}
