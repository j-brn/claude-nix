//! What the listeners share: serving connections, and passing a browser's request on to a
//! review's container.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, ensure};
use axum::body::Body;
use axum::http::header::{
    AUTHORIZATION, CACHE_CONTROL, CONNECTION, CONTENT_ENCODING, CONTENT_LENGTH,
    CONTENT_SECURITY_POLICY, CONTENT_TYPE, EXPECT, FORWARDED, HOST, HeaderName, HeaderValue,
    REFERRER_POLICY, TRANSFER_ENCODING, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Request, StatusCode, Uri, Version};
use axum::response::Response;
use axum::{Extension, Router};
use hyper::body::Incoming;
use hyper::client::conn::http1 as client;
use hyper::server::conn::http1 as server;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time;

use crate::registry::{Registry, Slot, Tunnel};
use crate::tunnel::{Hex, Id, Stream};

/// The time for the head of a request that comes through the reverse proxy.
pub const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
/// The buffer of a connection, which a slow browser can keep full.
const MAX_BUFFER: usize = 32 << 10;
const REVIEW_ID: &str = "review-id";
const DROPPED_FROM_REQUEST: [HeaderName; 14] = [
    CONNECTION,
    HeaderName::from_static("keep-alive"),
    HeaderName::from_static("proxy-connection"),
    HeaderName::from_static("proxy-authenticate"),
    HeaderName::from_static("proxy-authorization"),
    HeaderName::from_static("te"),
    HeaderName::from_static("trailer"),
    TRANSFER_ENCODING,
    HeaderName::from_static("upgrade"),
    AUTHORIZATION,
    FORWARDED,
    HeaderName::from_static("x-real-ip"),
    // The relay asks for the body itself, so a container has no reason to answer 100.
    EXPECT,
    // Set again from the body as it was received.
    CONTENT_LENGTH,
];
const PASSED_TO_BROWSER: [HeaderName; 7] = [
    CONTENT_TYPE,
    CONTENT_LENGTH,
    CONTENT_ENCODING,
    CACHE_CONTROL,
    CONTENT_SECURITY_POLICY,
    REFERRER_POLICY,
    X_CONTENT_TYPE_OPTIONS,
];

/// A status with a plain text line, where a listener answers itself.
pub type Refusal = (StatusCode, &'static str);

/// Where a request leaves the permit that its connection holds until it ends.
type Held = Arc<Mutex<Option<OwnedSemaphorePermit>>>;

/// The refusal of a path that belongs to no review.
pub const NOT_FOUND: Refusal = (StatusCode::NOT_FOUND, "no such review");

/// Serves `router` on `listener` for as long as the program runs, with at most `connections` at
/// once, which have `head` for the head of a request and end after `lifetime`, if there is one.
/// Without `keep_alive` each of them has one request.
pub async fn serve(
    listener: TcpListener,
    router: Router,
    connections: usize,
    head: Duration,
    keep_alive: bool,
    lifetime: Option<Duration>,
) {
    let slots = Arc::new(Semaphore::new(connections));
    let mut server = server::Builder::new();

    server
        .timer(TokioTimer::new())
        .header_read_timeout(head)
        .keep_alive(keep_alive)
        .max_buf_size(MAX_BUFFER);

    loop {
        let slot = Arc::clone(&slots)
            .acquire_owned()
            .await
            .expect("the semaphore is never closed");
        let Ok((conn, _)) = listener.accept().await else {
            // Out of descriptors or memory: wait for some to free up.
            time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        // Without it small writes only leave later.
        let _ = conn.set_nodelay(true);
        let held = Held::default();
        let service = TowerToHyperService::new(router.clone().layer(Extension(Arc::clone(&held))));
        let connection = server
            .serve_connection(TokioIo::new(conn), service)
            .with_upgrades();

        tokio::spawn(async move {
            // A client that hangs up early is no failure of the server.
            let _ = match lifetime {
                Some(lifetime) => time::timeout(lifetime, connection).await.unwrap_or(Ok(())),
                None => connection.await,
            };

            // An upgraded connection goes on without its slot; the registry bounds those.
            drop((
                slot,
                held.lock().expect("no holder of the lock panics").take(),
            ));
        });
    }
}

/// The first segment of the path, when it is `N` hex digits.
pub fn first_segment<const N: usize>(uri: &Uri) -> Option<Hex<N>> {
    let segment = uri.path().strip_prefix('/')?.split('/').next()?;

    Hex::try_from(segment.to_owned()).ok()
}

/// Passes a request on to the container of `id` with `host` as its `Host`. Of the response's
/// headers the browser gets the ones that every page may set and those that `passed` accepts.
pub async fn forward(
    registry: &Registry,
    id: &Id,
    host: &HeaderValue,
    (mut parts, body): (Parts, Body),
    passed: impl Fn(&HeaderName, &HeaderValue) -> bool,
) -> Result<Response, Refusal> {
    strip_request(&mut parts.headers);
    parts.headers.insert(HOST, host.clone());
    parts.uri = parts.uri.path_and_query().cloned().ok_or(NOT_FOUND)?.into();
    parts.version = Version::HTTP_11;

    let held: Held = parts
        .extensions
        .remove()
        .expect("`serve` gives it to every request");
    let request = Request::from_parts(parts, body);
    let Some(Tunnel {
        stream,
        slot,
        permit,
    }) = registry.connect(id).await
    else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "the review's machine does not answer",
        ));
    };

    // The body ends before the browser's connection, which lasts until the response is flushed.
    *held.lock().expect("no holder of the lock panics") = Some(permit);

    let response = match exchange(stream, slot, request, id).await {
        Ok(response) => response,
        Err(e) => {
            eprintln!("claude-review-relay: review {id}: {e:#}");

            return Err((StatusCode::BAD_GATEWAY, "the review did not answer"));
        }
    };
    let (parts, body) = response.into_parts();
    let chunked = parts.headers.contains_key(TRANSFER_ENCODING);
    let mut response = Response::new(Body::new(body));

    *response.status_mut() = parts.status;

    for (name, value) in &parts.headers {
        let listed = PASSED_TO_BROWSER.contains(name) && !(chunked && name == CONTENT_LENGTH);

        if listed || passed(name, value) {
            response.headers_mut().append(name, value.clone());
        }
    }

    Ok(response)
}

fn strip_request(headers: &mut HeaderMap) {
    let named: Vec<HeaderName> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|n| HeaderName::from_bytes(n.trim().as_bytes()).ok())
        .collect();
    let by_proxies = headers
        .keys()
        .filter(|name| {
            name.as_str().starts_with("x-forwarded-")
                || name.as_str().starts_with("x-auth-request-")
        })
        .cloned();
    let dropped: Vec<HeaderName> = by_proxies
        .chain(named)
        .chain(DROPPED_FROM_REQUEST)
        .collect();

    for name in dropped {
        headers.remove(name);
    }
}

async fn exchange(
    stream: Stream,
    slot: Slot,
    request: Request<Body>,
    id: &Id,
) -> Result<Response<Incoming>> {
    let (mut sender, connection) = client::Builder::new()
        .max_buf_size(MAX_BUFFER)
        .handshake(stream.into_inner())
        .await?;

    tokio::spawn(async move {
        // Its failure reaches the request or the response's body.
        let _ = connection.await;

        drop(slot);
    });

    let response = sender.send_request(request).await?;
    let mut ids = response.headers().get_all(REVIEW_ID).iter();

    ensure!(
        !response.status().is_informational(),
        "the container switched the protocol"
    );
    ensure!(
        ids.next().is_some_and(|v| *v == id.to_string()) && ids.next().is_none(),
        "the response does not carry the review's id"
    );

    Ok(response)
}
