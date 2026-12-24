//! HTTP helpers for both the client side and the upstream side.

use std::net::Ipv4Addr;
use std::time::Duration;

use axum::BoxError;
use axum::body::{Body, Bytes};
use axum::http::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, HOST};
use axum::http::{HeaderMap, HeaderValue, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use http_body_util::{Full, Limited};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::time;

const MAX_RESPONSE: usize = 16 << 20;
pub(crate) const MAX_HEAD: usize = 64 << 10;
pub(crate) const MAX_HEADERS: usize = 100;
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(600);

pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) body: Option<Value>,
    pub(crate) session: Option<String>,
}

impl Reply {
    pub(crate) fn status(status: u16) -> Self {
        Self {
            status,
            body: None,
            session: None,
        }
    }

    pub(crate) fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            body: Some(body),
            session: None,
        }
    }
}

impl IntoResponse for Reply {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::BAD_GATEWAY);
        let data = self.body.as_ref().map(Value::to_string).unwrap_or_default();
        let length = HeaderValue::from(data.len());
        let mut response = (status, Body::from(data)).into_response();
        let headers = response.headers_mut();

        headers.insert(CONTENT_LENGTH, length);

        if self.body.is_some() {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        }

        if let Some(session) = self.session.and_then(|s| HeaderValue::try_from(s).ok()) {
            headers.insert("mcp-session-id", session);
        }

        response
    }
}

pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) session: Option<String>,
    pub(crate) content_type: String,
    pub(crate) data: Bytes,
}

pub(crate) fn token(value: &str) -> bool {
    (1..=128).contains(&value.len()) && value.bytes().all(|b| (b'!'..=b'~').contains(&b))
}

pub(crate) fn media_type(value: Option<&str>) -> String {
    value
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_lowercase()
}

pub(crate) fn values<'a>(headers: &'a HeaderMap, name: &str) -> impl Iterator<Item = String> + 'a {
    headers
        .get_all(name)
        .into_iter()
        .map(|value| String::from_utf8_lossy(value.as_bytes()).trim().to_string())
}

pub(crate) fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    values(headers, name).next()
}

pub(crate) async fn call_upstream(
    port: u16,
    verb: &str,
    body: Option<&Value>,
    session: Option<&str>,
    version: Option<&str>,
) -> Result<Answer, BoxError> {
    use http_body_util::BodyExt;

    let data = body.map(Value::to_string).unwrap_or_default();
    let mut request = Request::builder()
        .method(verb)
        .uri("/stream")
        .header(HOST, format!("127.0.0.1:{port}"))
        .header(ACCEPT_ENCODING, "identity")
        .header(ACCEPT, "application/json, text/event-stream");

    if body.is_some() {
        request = request
            .header(CONTENT_TYPE, "application/json")
            .header(CONTENT_LENGTH, data.len());
    }

    for (name, value) in [
        ("mcp-session-id", session),
        ("mcp-protocol-version", version),
    ] {
        if let Some(value) = value {
            request = request.header(name, value);
        }
    }

    let request = request.body(Full::new(Bytes::from(data)))?;

    time::timeout(UPSTREAM_TIMEOUT, async {
        let conn = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
        let (mut sender, conn) = http1::Builder::new()
            .max_buf_size(MAX_HEAD)
            .max_header_size(MAX_HEAD)
            .max_headers(MAX_HEADERS)
            .handshake(TokioIo::new(conn))
            .await?;

        tokio::spawn(conn);

        let (parts, body) = sender.send_request(request).await?.into_parts();
        let data = Limited::new(body, MAX_RESPONSE).collect().await?.to_bytes();

        Ok::<_, BoxError>(Answer {
            status: parts.status.as_u16(),
            session: header(&parts.headers, "mcp-session-id").filter(|s| token(s)),
            content_type: media_type(header(&parts.headers, "content-type").as_deref()),
            data,
        })
    })
    .await?
}
