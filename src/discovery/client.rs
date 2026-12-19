//! Mesmo cliente para chamadas do catálogo e do gateway.
use super::{Discovery, Error, Result, validate_name};
use crate::resilience::{Config, Policy};
use reqwest::{Certificate, Client, Identity, redirect, retry};
use std::collections::BTreeMap;

pub(super) fn build(tls: Option<(&[u8], &[u8], &[u8])>) -> Result<Client> {
    let mut builder = Client::builder()
        .redirect(redirect::Policy::none())
        .no_proxy()
        .retry(retry::never())
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd();
    if let Some((ca, cert, key)) = tls {
        let bundle = Certificate::from_pem_bundle(ca).map_err(|_| Error::Tls)?;
        if bundle.is_empty()
            || !cert
                .windows(27)
                .any(|w| w == b"-----BEGIN CERTIFICATE-----")
        {
            return Err(Error::Tls);
        }
        let pem = [cert, b"\n", key].concat();
        let identity = Identity::from_pem(&pem).map_err(|_| Error::Tls)?;
        builder = builder
            .https_only(true)
            .tls_built_in_root_certs(false)
            .identity(identity);
        for root in bundle {
            builder = builder.add_root_certificate(root);
        }
    }
    builder.build().map_err(|_| {
        if tls.is_some() {
            Error::Tls
        } else {
            Error::Configuration
        }
    })
}

impl Discovery {
    /// O certificado vale para todas as origens deste catálogo. Use um catálogo
    /// separado para cada domínio de confiança. Apenas HTTPS é permitido.
    pub fn with_mtls(mut self, ca: &[u8], cert: &[u8], key: &[u8]) -> Result<Self> {
        if self.fixed.values().flatten().any(|u| u.scheme() != "https") {
            return Err(Error::Tls);
        }
        self.client = build(Some((ca, cert, key)))?;
        Ok(self)
    }

    /// Um bulkhead por serviço. As cópias e o gateway compartilham permissões.
    pub fn with_resilience(mut self, raw: &str) -> Result<Self> {
        if raw.len() > 65_536 {
            return Err(Error::Configuration);
        }
        let configs: BTreeMap<String, Config> =
            serde_json::from_str(raw).map_err(|_| Error::Configuration)?;
        if configs.len() > 256 {
            return Err(Error::Configuration);
        }
        let mut policies = BTreeMap::new();
        for (name, cfg) in configs {
            validate_name(&name)?;
            policies.insert(name, Policy::new(cfg).map_err(|_| Error::Configuration)?);
        }
        self.policies = policies.into();
        Ok(self)
    }

    pub fn resilience(&self, name: &str) -> Option<&Policy> {
        self.policies.get(name)
    }
}
