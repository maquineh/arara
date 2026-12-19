//! HashiCorp Vault KV v2. Use [`bootstrap_sync`] no início de `main`,
//! antes do Tokio, ou [`Vault::read`] para consumir os valores em memória.
//!
//! `bootstrap_sync` substitui o processo no Unix. É destinado a executáveis,
//! nunca a handlers HTTP, jobs ou bibliotecas que rodam no processo de terceiros.

use std::{
    collections::BTreeMap, env, fs::File, io::Read, path::Path, process::Command, time::Duration,
};

use reqwest::{Certificate, Client, RequestBuilder, StatusCode, header::HeaderValue};
use serde::{Deserialize, de::DeserializeOwned};
use thiserror::Error;
use url::{Host, Url};

const PREFIX: &str = "ARARA_VAULT_";
const DEFAULT_JWT: &str = "/var/run/secrets/kubernetes.io/serviceaccount/token";
const MAX_BODY: usize = 128 * 1024;
const MAX_CREDENTIAL: usize = 16 * 1024;

/// As únicas variáveis que podem ser definidas pela resposta do cofre.
pub const ALLOWED_KEYS: &[&str] = &[
    "ARARA_POSTGRES_URL",
    "ARARA_ORACLE_USER",
    "ARARA_ORACLE_PASSWORD",
    "ARARA_ORACLE_DSN",
    "ARARA_REDIS_URL",
    "ARARA_CRON_REDIS_URL",
    "ARARA_DISCOVERY_URL",
    "ARARA_EVENT_BUS_URL",
    "ARARA_RABBITMQ_URL",
    "ARARA_KAFKA_USERNAME",
    "ARARA_KAFKA_PASSWORD",
    "ARARA_METRICS_TOKEN",
    "ARARA_GRPC_TOKEN",
    "ARARA_IDENTITY_KEY",
    "ARARA_AUDIT_KEY",
];

/// Erros deliberadamente sem URL, caminho, token ou corpo da resposta.
#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum VaultError {
    #[error("configuração ARARA_VAULT_* inválida ou incompleta")]
    Configuration,
    #[error("falha ao carregar a credencial do Vault")]
    Credential,
    #[error("falha na configuração TLS do Vault")]
    Tls,
    #[error("falha de transporte ou tempo esgotado no Vault")]
    Transport,
    #[error("autenticação ou acesso negado pelo Vault")]
    Denied,
    #[error("segredo do Vault indisponível")]
    Unavailable,
    #[error("resposta inválida ou excessiva do Vault")]
    Response,
    #[error("segredo do Vault incompleto, inválido ou com chave proibida")]
    Secret,
    #[error("falha ao iniciar a aplicação com o Vault")]
    Launch,
}
use VaultError as Error;

enum Auth {
    File(String),
    Kubernetes {
        url: Url,
        role: String,
        jwt_file: String,
    },
}

/// Cliente para um único caminho KV v2. Cada leitura reabre a credencial.
pub struct Vault {
    client: Client,
    url: Url,
    auth: Auth,
    required: Vec<String>,
}

/// Valores validados. Sem implementações de `Debug`, `Display` ou `Serialize`.
pub struct Secrets(BTreeMap<String, String>);

impl Secrets {
    /// A aplicação controla o uso e o tempo de vida do valor recebido.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }
}

fn segment(s: &str) -> bool {
    !matches!(s, "" | "." | "..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn origin(raw: &str, dev_http: bool) -> Result<Url, Error> {
    let raw = raw.strip_suffix('/').unwrap_or(raw);
    let (scheme, authority) = raw.split_once("://").ok_or(Error::Configuration)?;
    if authority.contains(['/', '\\', '@', '?', '#']) || !raw.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(Error::Configuration);
    }
    let url = Url::parse(raw).map_err(|_| Error::Configuration)?;
    let loopback = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback() && authority.starts_with("127."),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    match scheme {
        "https" if !dev_http => Ok(url),
        "http" if dev_http && loopback => Ok(url),
        _ => Err(Error::Configuration),
    }
}

fn read_file(path: &str, limit: usize) -> Option<Vec<u8>> {
    let path = Path::new(path);
    if !path.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (!bytes.is_empty() && bytes.len() <= limit).then_some(bytes)
}

fn valid_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_CREDENTIAL && s.bytes().all(|b| b.is_ascii_graphic())
}

fn credential(path: &str) -> Result<String, Error> {
    let bytes = read_file(path, MAX_CREDENTIAL).ok_or(Error::Credential)?;
    let value = std::str::from_utf8(&bytes).map_err(|_| Error::Credential)?;
    let value = value.trim_end_matches(['\r', '\n']);
    if !valid_token(value) {
        return Err(Error::Credential);
    }
    Ok(value.into())
}

#[derive(Deserialize)]
struct Login {
    auth: ClientToken,
}
#[derive(Deserialize)]
struct ClientToken {
    client_token: String,
}
#[derive(Deserialize)]
struct Kv {
    data: KvData,
}
#[derive(Deserialize)]
struct KvData {
    data: BTreeMap<String, String>,
    metadata: Metadata,
}
#[derive(Deserialize)]
struct Metadata {
    version: u64,
    destroyed: bool,
    deletion_time: String,
}

async fn request<T: DeserializeOwned>(builder: RequestBuilder) -> Result<T, Error> {
    let mut response = builder
        .header("X-Vault-Request", "true")
        .send()
        .await
        .map_err(|_| Error::Transport)?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Error::Denied),
        _ => return Err(Error::Unavailable),
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
        if chunk.len() > MAX_BODY - bytes.len() {
            return Err(Error::Response);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Response)
}

fn environment() -> Result<BTreeMap<String, String>, Error> {
    env::vars_os()
        .filter_map(|(k, v)| {
            let k = k.into_string().ok()?;
            let name = k.strip_prefix(PREFIX)?;
            Some(
                v.into_string()
                    .map(|s| (name.to_owned(), s))
                    .map_err(|_| Error::Configuration),
            )
        })
        .collect()
}

impl Vault {
    /// Sem nenhuma variável `ARARA_VAULT_*`, retorna `Ok(None)`. Configurações
    /// parciais geram erro antes da primeira requisição.
    pub fn from_env() -> Result<Option<Self>, Error> {
        let options = environment()?;
        if options.is_empty() {
            return Ok(None);
        }
        Self::from_options(options).map(Some)
    }

    /// Configuração sem o prefixo `ARARA_VAULT_`, com `ADDR`, `PATH` e
    /// `TOKEN_FILE` ou `K8S_ROLE`. Opções desconhecidas são rejeitadas.
    pub fn from_options(mut options: BTreeMap<String, String>) -> Result<Self, Error> {
        if options.values().any(|v| v.trim().is_empty()) {
            return Err(Error::Configuration);
        }
        let dev_http = match options.remove("DEV_HTTP").as_deref() {
            None | Some("0") => false,
            Some("1") => true,
            _ => return Err(Error::Configuration),
        };
        let base = origin(
            &options.remove("ADDR").ok_or(Error::Configuration)?,
            dev_http,
        )?;
        let mount = options.remove("MOUNT").unwrap_or_else(|| "secret".into());
        let path = options.remove("PATH").ok_or(Error::Configuration)?;
        if !segment(&mount) || !path.split('/').all(segment) {
            return Err(Error::Configuration);
        }
        let url = base
            .join(&format!("/v1/{mount}/data/{path}"))
            .map_err(|_| Error::Configuration)?;
        let auth = match (options.remove("TOKEN_FILE"), options.remove("K8S_ROLE")) {
            (Some(file), None) => Auth::File(file),
            (None, Some(role)) if segment(&role) => {
                let mount = options
                    .remove("K8S_MOUNT")
                    .unwrap_or_else(|| "kubernetes".into());
                if !segment(&mount) {
                    return Err(Error::Configuration);
                }
                let url = base
                    .join(&format!("/v1/auth/{mount}/login"))
                    .map_err(|_| Error::Configuration)?;
                let jwt_file = options
                    .remove("K8S_JWT_FILE")
                    .unwrap_or_else(|| DEFAULT_JWT.into());
                Auth::Kubernetes {
                    url,
                    role,
                    jwt_file,
                }
            }
            _ => return Err(Error::Configuration),
        };
        let mut required = Vec::new();
        if let Some(keys) = options.remove("REQUIRED") {
            for key in keys.split(',').map(str::trim) {
                if !ALLOWED_KEYS.contains(&key) {
                    return Err(Error::Configuration);
                }
                required.push(key.to_owned());
            }
        }
        let mut client = Client::builder()
            .https_only(!dev_http)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(5));
        if let Some(path) = options.remove("CA") {
            if dev_http {
                return Err(Error::Configuration);
            }
            let bytes = read_file(&path, 1024 * 1024).ok_or(Error::Tls)?;
            let roots = Certificate::from_pem_bundle(&bytes).map_err(|_| Error::Tls)?;
            if roots.is_empty() {
                return Err(Error::Tls);
            }
            client = client.tls_built_in_root_certs(false);
            for root in roots {
                client = client.add_root_certificate(root);
            }
        }
        if !options.is_empty() {
            return Err(Error::Configuration);
        }
        let client = client.build().map_err(|_| Error::Tls)?;
        Ok(Self {
            client,
            url,
            auth,
            required,
        })
    }

    /// Autentica e lê a versão atual do segredo. Não altera o ambiente.
    pub async fn read(&self) -> Result<Secrets, Error> {
        let token = match &self.auth {
            Auth::File(path) => credential(path)?,
            Auth::Kubernetes {
                url,
                role,
                jwt_file,
            } => {
                let jwt = credential(jwt_file)?;
                let login: Login = request(
                    self.client
                        .post(url.clone())
                        .json(&serde_json::json!({"role": role, "jwt": jwt})),
                )
                .await?;
                login.auth.client_token
            }
        };
        if !valid_token(&token) {
            return Err(Error::Credential);
        }
        let mut token = HeaderValue::from_str(&token).map_err(|_| Error::Credential)?;
        token.set_sensitive(true);
        let kv: Kv = request(
            self.client
                .get(self.url.clone())
                .header("X-Vault-Token", token),
        )
        .await?;
        let KvData { data, metadata } = kv.data;
        if metadata.version == 0 || metadata.destroyed || !metadata.deletion_time.is_empty() {
            return Err(Error::Unavailable);
        }
        if data.is_empty()
            || data.iter().any(|(key, value)| {
                !ALLOWED_KEYS.contains(&key.as_str())
                    || value.trim().is_empty()
                    || value.chars().any(char::is_control)
            })
            || self.required.iter().any(|key| !data.contains_key(key))
        {
            return Err(Error::Secret);
        }
        Ok(Secrets(data))
    }
}

/// Execute uma vez no início de `main`, antes de criar runtimes ou threads.
/// Sem configuração, retorna imediatamente. Se ativado, relança o executável
/// com os valores no ambiente, preservando os argumentos e retirando todas
/// as opções `ARARA_VAULT_*` para que o novo processo não repita a leitura.
/// No Unix mantém o PID. Em outras plataformas aguarda a saída do filho.
pub fn bootstrap_sync() -> Result<(), Error> {
    let Some(vault) = Vault::from_env()? else {
        return Ok(());
    };
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err(Error::Launch);
    }
    let secrets = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Error::Launch)?
        .block_on(vault.read())?;
    let mut child = Command::new(env::current_exe().map_err(|_| Error::Launch)?);
    child.args(env::args_os().skip(1)).envs(secrets.0);
    for key in environment()?.keys() {
        child.env_remove(format!("{PREFIX}{key}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let _error = child.exec();
        Err(Error::Launch)
    }
    #[cfg(not(unix))]
    {
        let status = child.status().map_err(|_| Error::Launch)?;
        std::process::exit(status.code().unwrap_or(1))
    }
}
