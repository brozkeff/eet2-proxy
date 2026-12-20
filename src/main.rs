#![forbid(unsafe_code)]

mod receipt;
mod rpc;
mod sale;
mod signing;

use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{get, post},
};
use rustls::{ClientConfig, RootCertStore, crypto::ring::cipher_suite};
use serde::{Deserialize, Serialize};
use tokio::{net::TcpListener, sync::Semaphore};
use zeroize::Zeroizing;

const RECEIPT_CA: &str = include_str!("../certs/receipt-ca.pem");

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Environment {
    #[default]
    Playground,
    Production,
}

impl Environment {
    fn is_playground(self) -> bool {
        matches!(self, Self::Playground)
    }

    fn endpoint(self) -> &'static str {
        match self {
            Self::Playground => "https://pg.trzbyeet.gov.cz/eet/services/EETServiceSOAP/v4",
            Self::Production => "https://trzbyeet.gov.cz/eet/services/EETServiceSOAP/v4",
        }
    }

    fn certificate_issuer(self) -> &'static str {
        match self {
            Self::Playground => include_str!("../certs/taxpayer-playground.pem"),
            Self::Production => include_str!("../certs/taxpayer-production.pem"),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default)]
    environment: Environment,
    #[serde(default = "default_listen")]
    listen: SocketAddr,
    pkcs12_path: PathBuf,
    password_file: PathBuf,
    token_file: Option<PathBuf>,
    #[serde(rename = "client")]
    _client: Option<toml::Table>,
}

fn version() -> &'static str {
    match env!("CARGO_PKG_VERSION") {
        "0.0.0" => "dev",
        version => version,
    }
}

fn default_listen() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 8787))
}

fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file =
        std::fs::File::open(path).with_context(|| format!("could not open {}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "file exceeds size limit");
    Ok(bytes)
}

fn read_text(path: &Path, limit: u64) -> Result<Zeroizing<String>> {
    let bytes = read_file(path, limit)?;
    String::from_utf8(bytes)
        .map(Zeroizing::new)
        .map_err(|_| anyhow::anyhow!("expected a UTF-8 file"))
}

fn line_without_ending(text: &str) -> &str {
    text.strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text)
}

fn tls_config() -> Result<ClientConfig> {
    // Keep a single crypto backend for HTTPS and the EET message signature.
    #[allow(deprecated)]
    let mut provider = rustls::crypto::ring::default_provider();
    provider.cipher_suites = vec![
        cipher_suite::TLS13_AES_256_GCM_SHA384,
        cipher_suite::TLS13_AES_128_GCM_SHA256,
        cipher_suite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
        cipher_suite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
    ];

    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Ok(ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

fn https_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls_config()?)
        .http1_only()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(10))
        .build()
        .context("could not initialize HTTPS")
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    if command.as_deref() == Some("--version".as_ref()) && args.next().is_none() {
        println!("eet2-wrapper {}", version());
        return Ok(());
    }

    if command.is_none() || command.as_deref() == Some("--help".as_ref()) {
        println!("eet2-wrapper serve --config PATH\neet2-wrapper --version");
        return Ok(());
    }

    ensure!(
        command.as_deref() == Some("serve".as_ref()),
        "expected 'serve --config PATH'"
    );
    ensure!(
        args.next().as_deref() == Some("--config".as_ref()),
        "expected --config PATH"
    );
    let path = PathBuf::from(args.next().context("missing config file path")?);
    ensure!(args.next().is_none(), "unexpected extra argument");
    let base = path.parent().context("expected a config file path")?;
    let config: Config = toml::from_str(&read_text(&path, 16 * 1024)?)
        .map_err(|_| anyhow::anyhow!("invalid TOML configuration"))?;
    run_server(config, base).await
}

async fn run_server(config: Config, base: &Path) -> Result<()> {
    let token = config
        .token_file
        .map(|path| read_text(&base.join(path), 512))
        .transpose()?
        .map(|text| Zeroizing::new(line_without_ending(&text).to_owned()));
    ensure!(
        config.listen.ip().is_loopback() || token.is_some(),
        "a non-loopback listener requires token_file"
    );
    if let Some(token) = &token {
        ensure!(
            token.len() >= 32
                && token
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
            "token must contain at least 32 URL-safe characters"
        );
    }

    let signer = {
        let archive = read_file(&base.join(config.pkcs12_path), 1024 * 1024)?;
        let password = read_text(&base.join(config.password_file), 4096)?;
        signing::Signer::import(
            &archive,
            line_without_ending(&password),
            config.environment.certificate_issuer(),
        )?
    };
    let state = Arc::new(rpc::State {
        environment: config.environment,
        signer,
        trust: receipt::ReceiptTrust::from_pem(RECEIPT_CA)?,
        token,
        client: https_client()?,
        requests: Semaphore::new(16),
    });

    let listener = TcpListener::bind(config.listen)
        .await
        .context("could not bind listener")?;
    eprintln!("eet2-wrapper listening on {}", listener.local_addr()?);
    let environment = config.environment;
    axum::serve(
        listener,
        Router::new()
            .route("/healthz", get(|| async { "ok" }))
            .route(
                "/info",
                get(move || async move {
                    axum::Json(serde_json::json!({
                        "name": "eet2-wrapper",
                        "version": version(),
                        "environment": environment,
                    }))
                }),
            )
            .route("/rpc", post(rpc::handle))
            .layer(DefaultBodyLimit::max(16 * 1024))
            .with_state(state),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}
