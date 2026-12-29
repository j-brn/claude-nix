//! The listener for the review pages, which the reverse proxy puts behind the sign-in.

use axum::Router;
use axum::extract::{Request, State};
use axum::http::header::{COOKIE, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::http::{NOT_FOUND, Refusal, first_segment, forward};
use crate::registry::Registry;
use crate::tunnel::Id;

const COOKIES: [&[u8]; 2] = [b"hr", b"dr"];

/// The reviews and the host that their pages are on.
pub struct Shell {
    pub registry: &'static Registry,
    pub host: HeaderValue,
}

pub fn router(shell: &'static Shell) -> Router {
    Router::new().fallback(handle).with_state(shell)
}

async fn handle(
    State(shell): State<&'static Shell>,
    request: Request,
) -> Result<Response, Refusal> {
    let (mut parts, body) = request.into_parts();

    // A service worker would outlive its review on the origin that all reviews share.
    if parts.headers.contains_key("service-worker") {
        return Err((StatusCode::FORBIDDEN, "no service workers"));
    }

    let id = first_segment(&parts.uri)
        .filter(|id| shell.registry.knows(id))
        .ok_or(NOT_FOUND)?;

    if parts.uri.path() == format!("/{id}") {
        let query = parts.uri.query().map(|q| format!("?{q}"));
        let location = format!("/{id}/{}", query.unwrap_or_default());

        return Ok((StatusCode::TEMPORARY_REDIRECT, [(LOCATION, location)]).into_response());
    }

    let cookies = own_cookies(&parts.headers);

    parts.headers.remove(COOKIE);

    if let Some(cookies) = cookies {
        parts.headers.insert(COOKIE, cookies);
    }

    forward(
        shell.registry,
        &id,
        &shell.host,
        (parts, body),
        |name, value| name == SET_COOKIE && sets_own_cookie(value, &id),
    )
    .await
}

fn own_cookies(headers: &HeaderMap) -> Option<HeaderValue> {
    let cookies: Vec<&[u8]> = headers
        .get_all(COOKIE)
        .iter()
        .flat_map(|v| v.as_bytes().split(|b| *b == b';'))
        .map(<[u8]>::trim_ascii)
        .filter(|cookie| COOKIES.contains(&split_pair(cookie).0))
        .collect();

    HeaderValue::from_bytes(&cookies.join(&b"; "[..]))
        .ok()
        .filter(|cookies| !cookies.is_empty())
}

/// Whether a `Set-Cookie` is one of a review's own and stays below the path of `id`.
fn sets_own_cookie(value: &HeaderValue, id: &Id) -> bool {
    let mut parts = value.as_bytes().split(|b| *b == b';').map(split_pair);
    let named = parts
        .next()
        .is_some_and(|(name, value)| COOKIES.contains(&name.trim_ascii()) && value.is_some());
    let mut paths = 0;

    for (name, value) in parts {
        let name = name.trim_ascii();

        if name.eq_ignore_ascii_case(b"domain") {
            return false;
        }

        if name.eq_ignore_ascii_case(b"path") {
            let path = value.unwrap_or_default().trim_ascii();

            if path != format!("/{id}/").as_bytes() {
                return false;
            }

            paths += 1;
        }
    }

    named && paths == 1
}

fn split_pair(pair: &[u8]) -> (&[u8], Option<&[u8]>) {
    match pair.iter().position(|b| *b == b'=') {
        Some(at) => (&pair[..at], Some(&pair[at + 1..])),
        None => (pair, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_cookie_passes_only_for_the_path_of_the_review() {
        let id = Id::try_from("0123456789abcdef".to_owned()).unwrap();

        for (value, passes) in [
            ("hr=x; HttpOnly; Path=/0123456789abcdef/; Secure", true),
            ("dr=x;path = /0123456789abcdef/", true),
            ("dr=x", false),
            ("dr=x; Path=/", false),
            ("dr=x; Path=/0123456789abcdef", false),
            ("dr=x; Path=/0123456789abcdef/x", false),
            ("dr=x; Path=\"/0123456789abcdef/\"", false),
            ("dr=x; Path=/0123456789abcdef/; Path=/", false),
            (
                "dr=x; Path=/0123456789abcdef/; Path=/0123456789abcdef/",
                false,
            ),
            ("dr=x; Path=/0123456789abcdef/; Domain=example.org", false),
            ("dr=x; Path=/0123456789abcdef/; domain", false),
            ("dr; Path=/0123456789abcdef/", false),
            ("=dr=x; Path=/0123456789abcdef/", false),
            ("DR=x; Path=/0123456789abcdef/", false),
            ("_oauth2_proxy=x; Path=/0123456789abcdef/", false),
            ("", false),
        ] {
            assert_eq!(
                sets_own_cookie(&HeaderValue::from_static(value), &id),
                passes,
                "{value}"
            );
        }
    }

    #[test]
    fn only_the_cookies_of_reviews_are_kept() {
        for (values, kept) in [
            (
                vec!["_oauth2_proxy=a; hr=b;dr=c; x=hr=d"],
                Some("hr=b; dr=c"),
            ),
            (vec!["dr=a", "hr=b; xhr=c"], Some("dr=a; hr=b")),
            (vec!["_oauth2_proxy=a", "hrx=b; HR=c"], None),
            (vec![], None),
        ] {
            let headers = values
                .iter()
                .map(|v| (COOKIE, HeaderValue::from_static(v)))
                .collect();

            assert_eq!(
                own_cookies(&headers),
                kept.map(HeaderValue::from_static),
                "{values:?}"
            );
        }
    }
}
