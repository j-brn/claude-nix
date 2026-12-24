//! The proxy's own responses and the requests it sends to difit.

use std::net::Ipv4Addr;

use anyhow::Result;
use axum::body::{Body, Bytes};
use axum::http::header::{
    ACCEPT_ENCODING, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, HOST, HeaderName,
    HeaderValue, RANGE, REFERRER_POLICY,
};
use axum::http::{HeaderMap, Request, StatusCode, Uri, Version};
use axum::response::Response;
use http_body_util::{BodyExt, Limited};
use hyper::body::Incoming;
use hyper::client::conn::http1 as client;
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

pub(crate) const HTML: &str = "text/html; charset=utf-8";
pub(crate) const TEXT: &str = "text/plain; charset=utf-8";
const HOP_BY_HOP: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];
const MAX_INDEX: usize = 1 << 20;
const BAR_TAG: &str = "<script src=\"/__hr/bar.js\" defer></script></head>";

pub(crate) fn page(
    status: StatusCode,
    content_type: &'static str,
    body: impl Into<Bytes>,
) -> Response {
    let mut response = Response::new(Body::from(body.into()));

    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));

    response
}

pub(crate) async fn send(port: u16, mut request: Request<Body>) -> Result<Response<Incoming>> {
    request
        .headers_mut()
        .insert(HOST, HeaderValue::try_from(format!("127.0.0.1:{port}"))?);

    let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
    let (mut sender, connection) = client::handshake(TokioIo::new(stream)).await?;

    tokio::spawn(connection);

    Ok(sender.send_request(request).await?)
}

fn strip_hop_by_hop(headers: &mut HeaderMap) {
    let named: Vec<HeaderName> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|n| HeaderName::from_bytes(n.trim().as_bytes()).ok())
        .collect();

    for name in named {
        headers.remove(name);
    }

    for name in HOP_BY_HOP {
        headers.remove(name);
    }
}

fn remove_prefixed(headers: &mut HeaderMap, prefix: &str) {
    let names: Vec<HeaderName> = headers
        .keys()
        .filter(|n| n.as_str().starts_with(prefix))
        .cloned()
        .collect();

    for name in names {
        headers.remove(name);
    }
}

/// `index` adds the bar to difit's page.
pub(crate) async fn forward(port: u16, request: Request<Body>, index: bool) -> Response {
    let (mut parts, body) = request.into_parts();

    strip_hop_by_hop(&mut parts.headers);
    parts.headers.remove(COOKIE);

    // The bar is added to the plain page, so it must come whole and uncompressed.
    if index {
        parts.headers.remove(ACCEPT_ENCODING);
        parts.headers.remove(RANGE);
        remove_prefixed(&mut parts.headers, "if-");
    }

    parts.uri = parts
        .uri
        .path_and_query()
        .cloned()
        .map_or_else(|| Uri::from_static("/"), Uri::from);
    parts.version = Version::HTTP_11;

    let response = match send(port, Request::from_parts(parts, body)).await {
        Ok(response) => response,
        Err(e) => {
            eprintln!("human-review-proxy: difit did not answer: {e:#}");

            return page(StatusCode::BAD_GATEWAY, TEXT, "difit did not answer");
        }
    };
    let (mut parts, body) = response.into_parts();

    strip_hop_by_hop(&mut parts.headers);
    remove_prefixed(&mut parts.headers, "access-control-");
    parts.headers.remove(REFERRER_POLICY);

    if !index || parts.status != StatusCode::OK {
        return Response::from_parts(parts, Body::new(body));
    }

    let Ok(index) = Limited::new(body, MAX_INDEX).collect().await else {
        return page(StatusCode::BAD_GATEWAY, TEXT, "difit's page did not arrive");
    };
    let index = String::from_utf8_lossy(&index.to_bytes()).replacen("</head>", BAR_TAG, 1);

    parts
        .headers
        .insert(CONTENT_LENGTH, HeaderValue::from(index.len()));

    Response::from_parts(parts, Body::from(index))
}
