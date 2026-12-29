//! The listener for the sandboxed frames of design reviews, which needs no sign-in.

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{ACCESS_CONTROL_ALLOW_ORIGIN, CONTENT_SECURITY_POLICY, COOKIE};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::http::{NOT_FOUND, Refusal, first_segment, forward};
use crate::registry::Registry;

/// The reviews, the host that their frames are on, and the policy for every response on it.
pub struct Frame {
    pub registry: &'static Registry,
    pub host: HeaderValue,
    pub policy: HeaderValue,
}

pub fn router(frame: &'static Frame) -> Router {
    Router::new().fallback(handle).with_state(frame)
}

async fn handle(State(frame): State<&'static Frame>, request: Request) -> Response {
    let mut response = answer(frame, request).await.into_response();

    // Beside the policies of the container, so that both hold.
    response
        .headers_mut()
        .append(CONTENT_SECURITY_POLICY, frame.policy.clone());

    response
}

async fn answer(frame: &Frame, request: Request) -> Result<Response, Refusal> {
    let (mut parts, _) = request.into_parts();

    if !matches!(parts.method, Method::GET | Method::HEAD) {
        return Err((StatusCode::METHOD_NOT_ALLOWED, "method not allowed"));
    }

    let mut destinations = parts.headers.get_all("sec-fetch-dest").iter();

    if destinations.any(|v| v == "document") {
        return Err((StatusCode::FORBIDDEN, "only inside a review page"));
    }

    let id = first_segment(&parts.uri)
        .and_then(|label| frame.registry.labelled(&label))
        .ok_or(NOT_FOUND)?;

    parts.headers.remove(COOKIE);

    forward(
        frame.registry,
        &id,
        &frame.host,
        (parts, Body::empty()),
        |name, _| name == ACCESS_CONTROL_ALLOW_ORIGIN || name == "x-dns-prefetch-control",
    )
    .await
}
