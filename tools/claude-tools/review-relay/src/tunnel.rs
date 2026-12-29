//! The tunnel between the machines and the relay: the listener that takes a machine's connections,
//! and what the relay says on a connection before a request's bytes.

use std::fmt;
use std::io::{self, ErrorKind};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::header::{AUTHORIZATION, CONNECTION, UPGRADE};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use hyper::upgrade::{self, Upgraded};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time;

use crate::http::Refusal;
use crate::registry::Registry;

/// The protocol name in the `Upgrade` header.
pub const PROTOCOL: HeaderValue = HeaderValue::from_static("review-tunnel");
/// The header that carries the frame label of a design review.
pub const FRAME: HeaderName = HeaderName::from_static("review-frame");
/// The most reviews of a machine.
pub const MAX_REVIEWS: usize = 16;
/// The most connections of a review.
pub const MAX_CONNECTIONS: usize = 32;
const OPEN: u8 = 1;
const ACK: u8 = 2;
const ACK_TIMEOUT: Duration = Duration::from_secs(2);
const UPGRADE_TIMEOUT: Duration = Duration::from_secs(10);

/// A tunnel connection after the upgrade.
pub type Stream = TokioIo<Upgraded>;

/// The id of a review.
pub type Id = Hex<16>;
/// The label of a design review's frame.
pub type Label = Hex<32>;

/// Exactly `N` lowercase hexadecimal digits.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hex<const N: usize>(String);

/// The text is no [`Hex`] of this length. The message does not repeat the text.
#[derive(Debug, thiserror::Error)]
#[error("not {0} lowercase hex characters")]
pub struct NotHex(usize);

impl<const N: usize> TryFrom<String> for Hex<N> {
    type Error = NotHex;

    fn try_from(text: String) -> Result<Self, NotHex> {
        let valid = text.len() == N && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));

        valid.then_some(Self(text)).ok_or(NotHex(N))
    }
}

impl<const N: usize> fmt::Display for Hex<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The route of the machines, which needs a machine's token.
pub fn router(registry: &'static Registry) -> Router {
    Router::new()
        .route("/_tunnel/{id}", get(accept))
        .with_state(registry)
}

async fn accept(
    State(registry): State<&'static Registry>,
    Path(id): Path<String>,
    mut request: Request,
) -> Result<Response, Refusal> {
    let headers = request.headers();
    let machine = bearer(headers)
        .and_then(|token| registry.machine(token))
        .ok_or((StatusCode::UNAUTHORIZED, "unknown token"))?;

    let upgrade = headers.get(UPGRADE).map(HeaderValue::as_bytes);

    if !upgrade.is_some_and(|v| v.eq_ignore_ascii_case(PROTOCOL.as_bytes())) {
        return Err((StatusCode::UPGRADE_REQUIRED, "no tunnel upgrade"));
    }

    let id = Id::try_from(id).map_err(|_| (StatusCode::BAD_REQUEST, "invalid id"))?;
    let label = label(headers).map_err(|_| (StatusCode::BAD_REQUEST, "invalid frame label"))?;
    let slot = registry.register(machine, id, label)?;
    let upgraded = upgrade::on(&mut request);

    tokio::spawn(async move {
        if let Ok(Ok(upgraded)) = time::timeout(UPGRADE_TIMEOUT, upgraded).await {
            slot.keep_spare(TokioIo::new(upgraded)).await;
        }
    });

    let headers = [
        (CONNECTION, HeaderValue::from_static("upgrade")),
        (UPGRADE, PROTOCOL),
    ];

    Ok((StatusCode::SWITCHING_PROTOCOLS, headers).into_response())
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

fn label(headers: &HeaderMap) -> Result<Option<Label>, NotHex> {
    let mut labels = headers.get_all(FRAME).iter();
    let Some(label) = labels.next() else {
        return Ok(None);
    };
    let label = String::from_utf8_lossy(label.as_bytes()).into_owned();

    if labels.next().is_some() {
        return Err(NotHex(32));
    }

    Label::try_from(label).map(Some)
}

/// The relay's side: has the host connect `stream` to the review's container. After an error the
/// container has seen nothing of a request.
pub async fn open(stream: &mut Stream) -> io::Result<()> {
    time::timeout(ACK_TIMEOUT, async {
        stream.write_u8(OPEN).await?;
        stream.flush().await?;
        expect(stream, ACK).await
    })
    .await?
}

async fn expect(stream: &mut Stream, byte: u8) -> io::Result<()> {
    if stream.read_u8().await? == byte {
        Ok(())
    } else {
        Err(ErrorKind::InvalidData.into())
    }
}
