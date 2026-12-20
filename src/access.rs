use std::{
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use ipnet::IpNet;
use subtle::{Choice, ConstantTimeEq};
use zeroize::Zeroizing;

const TOKEN_FILE_LIMIT: u64 = 16 * 1024;
const CLIENT_IP_HEADER: &str = "x-real-ip";

pub(crate) struct Access {
    token_file: PathBuf,
    behind_proxy: bool,
    allowed_ips: Option<Vec<IpNet>>,
}

impl Access {
    pub(crate) fn configure(
        listen: SocketAddr,
        behind_proxy: bool,
        token_file: Option<PathBuf>,
        allowed_ips: Option<Vec<String>>,
    ) -> Result<Option<Arc<Self>>> {
        ensure!(
            !behind_proxy || listen.ip().is_loopback(),
            "--behind-proxy requires a loopback listener"
        );
        ensure!(
            behind_proxy || allowed_ips.is_none(),
            "allowed_ips requires --behind-proxy"
        );
        let Some(token_file) = token_file else {
            ensure!(
                !behind_proxy && listen.ip().is_loopback(),
                "this listener requires token_file"
            );
            return Ok(None);
        };
        let allowed_ips = allowed_ips
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| {
                        entry
                            .parse::<IpNet>()
                            .or_else(|_| entry.parse::<IpAddr>().map(IpNet::from))
                            .with_context(|| format!("invalid allowed_ips entry: {entry}"))
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?;
        read_tokens(&token_file)
            .with_context(|| format!("could not load token file {}", token_file.display()))?;
        Ok(Some(Arc::new(Self {
            token_file,
            behind_proxy,
            allowed_ips,
        })))
    }

    fn allows_peer(&self, headers: &HeaderMap) -> bool {
        !self.behind_proxy
            || single_header(headers, CLIENT_IP_HEADER)
                .and_then(|value| value.parse::<IpAddr>().ok())
                .is_some_and(|address| {
                    self.allowed_ips.as_ref().is_none_or(|networks| {
                        networks.iter().any(|network| {
                            network.contains(&address) || network.contains(&address.to_canonical())
                        })
                    })
                })
    }
}

fn read_tokens(path: &Path) -> Result<Zeroizing<String>> {
    ensure!(
        path.metadata()?.is_file(),
        "token_file must be a regular file"
    );
    let tokens = crate::read_text(path, TOKEN_FILE_LIMIT)?;
    ensure!(
        !tokens.is_empty() && tokens.lines().all(valid_token),
        "token_file must contain one or more lines of 32 to 512 URL-safe characters"
    );
    Ok(tokens)
}

fn valid_token(token: &str) -> bool {
    (32..=512).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let (scheme, token) =
        single_header(headers, header::AUTHORIZATION.as_str())?.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && valid_token(token)).then_some(token)
}

fn authorized(tokens: &str, candidate: &str) -> bool {
    let mut matched = Choice::from(0);
    for token in tokens.lines() {
        matched |= token.as_bytes().ct_eq(candidate.as_bytes());
    }
    bool::from(matched)
}

pub(crate) async fn enforce(
    State(access): State<Arc<Access>>,
    request: Request,
    next: Next,
) -> Response {
    if !access.allows_peer(request.headers()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(candidate) = bearer(request.headers()) {
        match tokio::task::spawn_blocking(move || read_tokens(&access.token_file)).await {
            Ok(Ok(tokens)) if authorized(&tokens, candidate) => return next.run(request).await,
            Ok(Ok(_)) => {}
            _ => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    }
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, middleware, routing::get};
    use std::{fs, time::Duration};
    use tokio::net::TcpListener;

    #[test]
    fn reverse_proxy_mode_requires_loopback_and_tokens() {
        let local = "127.0.0.1:8787".parse().unwrap();
        let wildcard = "0.0.0.0:8787".parse().unwrap();
        assert!(
            Access::configure(local, false, None, None)
                .unwrap()
                .is_none()
        );
        assert!(Access::configure(local, true, None, None).is_err());
        assert!(Access::configure(wildcard, true, Some("tokens".into()), None).is_err());
        assert!(Access::configure(local, false, None, Some(vec![])).is_err());
        assert!(
            Access::configure(
                local,
                true,
                Some("tokens".into()),
                Some(vec!["192.0.2.0/33".into()])
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn requires_allowed_peer_and_bearer_and_rotates_without_restart() {
        const OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        const NEW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let directory = std::env::temp_dir().join(format!("eet-access-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let token_file = directory.join("tokens");
        let replacement = directory.join("replacement");
        let replace = |contents: &str| {
            fs::write(&replacement, contents).unwrap();
            fs::rename(&replacement, &token_file).unwrap();
        };
        replace(OLD);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let access = Access::configure(
            address,
            true,
            Some(token_file.clone()),
            Some(vec!["192.0.2.0/24".into(), "2001:db8::1".into()]),
        )
        .unwrap()
        .unwrap();
        let app = Router::new()
            .route("/healthz", get(|| async { "ok" }))
            .route_layer(middleware::from_fn_with_state(access, enforce));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(crate::tls_config().unwrap())
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let request = || client.get(format!("http://{address}/healthz"));
        let allowed = || request().header(CLIENT_IP_HEADER, "192.0.2.10");
        let status = |r: reqwest::RequestBuilder| async move { r.send().await.unwrap().status() };
        assert_eq!(
            status(request().bearer_auth(OLD)).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status(
                request()
                    .header("X-Forwarded-For", "192.0.2.10")
                    .bearer_auth(OLD)
            )
            .await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status(
                allowed()
                    .header(CLIENT_IP_HEADER, "192.0.2.10")
                    .bearer_auth(OLD)
            )
            .await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status(
                request()
                    .header(CLIENT_IP_HEADER, "198.51.100.10")
                    .bearer_auth(OLD)
            )
            .await,
            StatusCode::FORBIDDEN
        );
        let challenge = allowed().send().await.unwrap();
        assert_eq!(challenge.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(challenge.headers()[header::WWW_AUTHENTICATE], "Bearer");
        assert_eq!(
            status(allowed().bearer_auth(OLD).bearer_auth(OLD)).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(status(allowed().bearer_auth(OLD)).await, StatusCode::OK);
        assert_eq!(
            status(allowed().bearer_auth(NEW)).await,
            StatusCode::UNAUTHORIZED
        );
        replace(&format!("{OLD}\r\n{NEW}\r\n"));
        assert_eq!(status(allowed().bearer_auth(OLD)).await, StatusCode::OK);
        assert_eq!(
            status(
                request()
                    .header(CLIENT_IP_HEADER, "2001:db8::1")
                    .bearer_auth(NEW)
            )
            .await,
            StatusCode::OK
        );
        replace(NEW);
        assert_eq!(
            status(allowed().bearer_auth(OLD)).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(status(allowed().bearer_auth(NEW)).await, StatusCode::OK);
        replace(&format!("{NEW}\ninvalid\n"));
        assert_eq!(
            status(allowed().bearer_auth(NEW)).await,
            StatusCode::SERVICE_UNAVAILABLE
        );
        fs::remove_file(token_file).unwrap();
        assert_eq!(
            status(allowed().bearer_auth(NEW)).await,
            StatusCode::SERVICE_UNAVAILABLE
        );
        server.abort();
        fs::remove_dir(directory).unwrap();
    }
}
