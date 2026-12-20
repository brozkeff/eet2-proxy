use std::sync::Arc;

use axum::{
    Json,
    body::Bytes,
    extract::State as AxumState,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use time::{OffsetDateTime, macros::format_description};
use tokio::sync::Semaphore;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{Environment, receipt, sale, signing};

pub(crate) struct State {
    pub environment: Environment,
    pub signer: signing::Signer,
    pub trust: receipt::ReceiptTrust,
    pub token: Option<Zeroizing<String>>,
    pub client: reqwest::Client,
    pub requests: Semaphore,
}

#[derive(Deserialize)]
struct Request {
    jsonrpc: String,
    #[serde(default, deserialize_with = "present_id")]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

fn present_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

fn error(id: Value, code: i32, message: impl Into<String>) -> Response {
    Json(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message.into()}}))
        .into_response()
}

fn result(id: Value, data: Value) -> Response {
    Json(json!({"jsonrpc":"2.0","id":id,"result":data})).into_response()
}

fn authorized(headers: &HeaderMap, token: Option<&str>) -> bool {
    let Some(token) = token else {
        return true;
    };
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Some((scheme, value)) = value.split_once(' ') else {
        return false;
    };
    scheme.eq_ignore_ascii_case("bearer") && bool::from(token.as_bytes().ct_eq(value.as_bytes()))
}

pub(crate) async fn handle(
    AxumState(state): AxumState<Arc<State>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !authorized(&headers, state.token.as_ref().map(|token| token.as_str())) {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
        )
            .into_response();
    }
    if !headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
        })
    {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let request: Request = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(error_value) if !error_value.is_data() => {
            return error(Value::Null, -32700, "Parse error");
        }
        Err(_) => return error(Value::Null, -32600, "Invalid request"),
    };
    if request.jsonrpc != "2.0" {
        return error(Value::Null, -32600, "Invalid request");
    }
    let Some(id) = request.id else {
        // Sale submissions need a caller that can receive their outcome.
        return StatusCode::NO_CONTENT.into_response();
    };
    if !id.is_string() && !id.is_i64() && !id.is_u64() {
        return error(
            Value::Null,
            -32600,
            "Expected a string or integer request ID",
        );
    }
    let verify = match request.method.as_str() {
        "eet.submit" => false,
        "eet.verify" => true,
        _ => return error(id, -32601, "Method not found"),
    };
    let params: sale::Params = match serde_json::from_value(request.params) {
        Ok(params) => params,
        Err(_) => {
            return error(
                id,
                -32602,
                "Expected an object with valid data and first_submission fields",
            );
        }
    };
    if let Err(failure) = params.validate(&state.signer.eic) {
        return error(id, -32602, failure.to_string());
    }
    let Ok(_permit) = state.requests.try_acquire() else {
        return error(id, -32000, "Proxy busy. No message was sent.");
    };

    let uuid = Uuid::new_v4();
    let envelope = OffsetDateTime::now_utc()
        .format(format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second]Z"
        ))
        .map_err(anyhow::Error::from)
        .and_then(|sent_at| params.xml(uuid, &sent_at, verify))
        .and_then(|xml| state.signer.envelope(&xml, uuid));
    let Ok(envelope) = envelope else {
        return error(
            id,
            -32603,
            "Could not sign the message. No message was sent.",
        );
    };
    result(id, forward(&state, uuid, verify, envelope).await)
}

async fn forward(state: &State, uuid: Uuid, verify: bool, envelope: String) -> Value {
    let response = state
        .client
        .post(state.environment.endpoint())
        .header(header::CONTENT_TYPE, "text/xml; charset=utf-8")
        .header("SOAPAction", "\"http://fs.gov.cz/eet/OdeslaniTrzby\"")
        .body(envelope)
        .send()
        .await;
    let mut response = match response {
        Ok(response) => response,
        Err(error) => return transport_failure(uuid, &error),
    };
    let transaction_id = response
        .headers()
        .get("X-Global-Transaction-Id")
        .and_then(|id| id.to_str().ok())
        .filter(|id| id.len() <= 128)
        .map(str::to_owned);
    if !response.status().is_success() {
        return delivery(
            uuid,
            "unknown",
            "upstream_http_error",
            transaction_id.as_deref(),
        );
    }

    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if body.len() + chunk.len() <= 128 * 1024 => {
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            _ => {
                return delivery(
                    uuid,
                    "unknown",
                    "response_unavailable",
                    transaction_id.as_deref(),
                );
            }
        }
    }

    let receipt = std::str::from_utf8(&body).ok().and_then(|body| {
        receipt::parse(
            body,
            uuid,
            verify,
            state.environment.is_playground(),
            &state.trust,
        )
        .ok()
    });
    if let Some(receipt) = receipt {
        let mut data = json!(receipt);
        if let Some(transaction_id) = transaction_id {
            data["upstream_transaction_id"] = json!(transaction_id);
        }
        return data;
    }

    delivery(
        uuid,
        "unknown",
        "invalid_eet_response",
        transaction_id.as_deref(),
    )
}

fn transport_failure(uuid: Uuid, error: &reqwest::Error) -> Value {
    if error.is_connect() {
        delivery(uuid, "not_sent", "connection_failed", None)
    } else {
        delivery(uuid, "unknown", "response_unavailable", None)
    }
}

fn delivery(uuid: Uuid, status: &str, reason: &str, transaction_id: Option<&str>) -> Value {
    let mut data = json!({"status":status,"message_uuid":uuid,"reason":reason});
    if let Some(transaction_id) = transaction_id {
        data["upstream_transaction_id"] = json!(transaction_id);
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_optional_bearer_token() {
        let mut headers = HeaderMap::new();
        assert!(authorized(&headers, None));
        assert!(!authorized(&headers, Some("secret")));
        headers.insert(header::AUTHORIZATION, "bearer secret".parse().unwrap());
        assert!(authorized(&headers, Some("secret")));
        assert!(!authorized(&headers, Some("different")));
    }

    #[tokio::test]
    async fn timeout_after_dispatch_has_unknown_outcome() {
        use axum::{Router, routing::post};
        use std::{
            sync::atomic::{AtomicBool, Ordering},
            time::Duration,
        };
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let received = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&received);
        let app = Router::new().route(
            "/",
            post(move || async move {
                observed.store(true, Ordering::Relaxed);
                std::future::pending::<StatusCode>().await
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::builder()
            .no_proxy()
            .tls_backend_preconfigured(crate::tls_config().unwrap())
            .build()
            .unwrap();
        let error = client
            .post(url)
            .timeout(Duration::from_secs(1))
            .send()
            .await
            .unwrap_err();
        server.abort();
        assert!(received.load(Ordering::Relaxed));
        assert!(error.is_timeout());
        assert_eq!(
            transport_failure(Uuid::new_v4(), &error)["status"],
            "unknown"
        );
    }
}
