//! Which requests a review server admits: the review's host, its origin, its token and its cookie,
//! what it answers when it sets the cookie or refuses, and the headers of its every response.

use std::env;

use axum::http::header::{
    CACHE_CONTROL, COOKIE, HOST, ORIGIN, REFERRER_POLICY, SET_COOKIE, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{Html, IntoResponse, Response};

/// A setting that is not the lowercase hex value it must be.
#[derive(Debug, thiserror::Error)]
#[error("{name} must be {len} lowercase hex characters")]
pub struct NotHex {
    name: String,
    len: usize,
}

/// Reads the environment variable `name`, which must hold `len` lowercase hex characters.
///
/// # Errors
///
/// Fails when the variable is unset or holds anything else.
pub fn hex_setting(name: &str, len: usize) -> Result<String, NotHex> {
    let value = env::var(name).unwrap_or_default();
    let valid = value.len() == len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));

    valid.then_some(value).ok_or_else(|| NotHex {
        name: name.to_owned(),
        len,
    })
}

/// What a request may reach.
pub enum Access {
    Forbidden,
    /// `GET /` with the token, which answers the page that sets the cookie.
    TokenPage,
    Granted,
}

/// The review's identity: the `id` its host is named after and the `token` its requests carry.
pub struct Review {
    id: String,
    token: String,
    cookie: &'static str,
}

impl Review {
    /// Reads the token and the id from the environment variables of these names; `cookie`
    /// names the cookie that carries the token.
    ///
    /// # Errors
    ///
    /// Fails unless the token is 64 and the id 16 lowercase hex characters.
    pub fn from_env(token_name: &str, id_name: &str, cookie: &'static str) -> Result<Self, NotHex> {
        // `check` compares both without decoding, which only holds for plain hex.
        let token = hex_setting(token_name, 64)?;
        let id = hex_setting(id_name, 16)?;

        Ok(Self { id, token, cookie })
    }

    /// The label of the review's host, `<id>.localhost`.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Checks a request head against the review, the Host header first.
    pub fn check(&self, parts: &Parts) -> Access {
        let headers = &parts.headers;
        let Some(host) = localhost_host(headers, &self.id) else {
            return Access::Forbidden;
        };
        let origin = format!("http://{host}");
        let path = parts.uri.path();
        let query = parts.uri.query().unwrap_or_default();

        if headers
            .get_all(ORIGIN)
            .iter()
            .any(|o| o.as_bytes() != origin.as_bytes())
        {
            return Access::Forbidden;
        }

        if path == "/" && !values(query, "t").is_empty() {
            let token_matches =
                matches!(values(query, "t").as_slice(), [t] if same(t, &self.token));

            if parts.method != Method::GET || !token_matches {
                return Access::Forbidden;
            }

            return Access::TokenPage;
        }

        if headers
            .get_all("sec-fetch-site")
            .iter()
            .any(|s| s != "same-origin" && s != "none")
            || !self.has_cookie(headers)
        {
            return Access::Forbidden;
        }

        Access::Granted
    }

    /// Answers [`Access::TokenPage`]: sets the cookie and leaves the URL that holds the token.
    pub fn token_page(&self, title: &'static str) -> Response {
        let headers = [
            (SET_COOKIE, self.set_cookie()),
            (REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
        ];
        let page = format!(
            "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"0;url=/\"><title>{title}</title><a href=\"/\">Open the review</a>\n"
        );

        (headers, Html(page)).into_response()
    }

    fn set_cookie(&self) -> HeaderValue {
        let cookie = format!(
            "{}={}; HttpOnly; SameSite=Strict; Path=/",
            self.cookie, self.token
        );

        HeaderValue::try_from(cookie).expect("the cookie's name and a hex token are plain ASCII")
    }

    fn has_cookie(&self, headers: &HeaderMap) -> bool {
        headers
            .get_all(COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|c| c.trim().strip_prefix(self.cookie)?.strip_prefix('='))
            .any(|v| same(v, &self.token))
    }
}

/// Answers [`Access::Forbidden`].
pub fn forbidden() -> Response {
    (
        StatusCode::FORBIDDEN,
        "Forbidden. Open the URL the session printed.",
    )
        .into_response()
}

/// Keeps the browser from storing a response and from guessing another type than the one it names.
pub fn forbid_storing_and_sniffing(headers: &mut HeaderMap) {
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
}

/// The request's Host when it is exactly one header of the form `<label>.localhost:<port>`.
pub fn localhost_host<'a>(headers: &'a HeaderMap, label: &str) -> Option<&'a str> {
    let mut hosts = headers.get_all(HOST).iter();
    let host = hosts.next()?.to_str().ok()?;
    let port = host.strip_prefix(label)?.strip_prefix(".localhost:")?;
    let valid =
        hosts.next().is_none() && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());

    valid.then_some(host)
}

// Time depends only on the length, so the token cannot be found byte by byte.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// The raw values of `name` in a query string or form body, without percent-decoding.
pub fn values<'a>(form: &'a str, name: &str) -> Vec<&'a str> {
    form.split('&')
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));

            (key == name).then_some(value)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;

    fn check(cookie: &str) -> Access {
        let review = Review {
            id: "id".into(),
            token: "tok".into(),
            cookie: "dr",
        };
        let parts = Request::builder()
            .uri("/x")
            .header("host", "id.localhost:1234")
            .header("cookie", format!("{cookie}=tok"))
            .body(())
            .unwrap()
            .into_parts()
            .0;

        review.check(&parts)
    }

    #[test]
    fn cookie_name_matches_exactly() {
        assert!(matches!(check("dr"), Access::Granted));

        for name in ["drx", "xdr", "hr"] {
            assert!(matches!(check(name), Access::Forbidden), "{name}");
        }
    }
}
