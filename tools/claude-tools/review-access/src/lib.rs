//! Which requests a review server admits: the review's hosts in their local and public form, its
//! origin, its token and its cookie, what it answers when it sets the cookie or refuses, and the
//! headers of its every response.

use std::env::{self, VarError};

use axum::http::header::{
    CACHE_CONTROL, COOKIE, HOST, ORIGIN, REFERRER_POLICY, SET_COOKIE, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::request::Parts;
use axum::http::uri::PathAndQuery;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};

const PUBLIC_HOST: &str = "REVIEW_PUBLIC_HOST";
const PUBLIC_FRAME_HOST: &str = "REVIEW_PUBLIC_FRAME_HOST";
// 16 random bytes in base64url without padding.
const TOKEN_LEN: usize = 22;

/// A setting that does not have the value it must have.
#[derive(Debug, thiserror::Error)]
pub enum BadSetting {
    #[error("{name} must be {len} lowercase hex characters")]
    NotHex { name: String, len: usize },
    #[error("{name} must be {TOKEN_LEN} base64url characters")]
    NotToken { name: String },
    #[error("{name} must be a host name of lowercase letters, digits, '.' and '-', without a port")]
    NotHost { name: &'static str },
    #[error("{PUBLIC_FRAME_HOST} and {PUBLIC_HOST} must be set together")]
    Unpaired,
}

fn hex_setting(name: &str, len: usize) -> Result<String, BadSetting> {
    let value = env::var(name).unwrap_or_default();
    let valid = value.len() == len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));

    valid.then_some(value).ok_or_else(|| BadSetting::NotHex {
        name: name.to_owned(),
        len,
    })
}

fn token_setting(name: &str) -> Result<String, BadSetting> {
    let value = env::var(name).unwrap_or_default();
    let valid = value.len() == TOKEN_LEN
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));

    valid.then_some(value).ok_or_else(|| BadSetting::NotToken {
        name: name.to_owned(),
    })
}

fn host_setting(name: &'static str) -> Result<Option<String>, BadSetting> {
    match env::var(name) {
        Err(VarError::NotPresent) => Ok(None),
        Ok(value) if value.is_empty() => Ok(None),
        // Without a check the value could add to the headers it ends up in.
        Ok(value)
            if value
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'z' | b'.' | b'-')) =>
        {
            Ok(Some(value))
        }
        _ => Err(BadSetting::NotHost { name }),
    }
}

/// The form of a review's address that a request names in its Host header.
pub enum HostForm {
    /// `http://<label>.localhost:<port>/`
    Local { port: String },
    /// `https://<public host>/<label>/`
    Public,
}

/// One of a review's hosts, which answers in the local form and, with a public host, in the
/// public form too.
pub struct Site {
    label: String,
    public_host: Option<String>,
}

impl Site {
    /// Whether this site answers in the public form too.
    pub fn has_public_host(&self) -> bool {
        self.public_host.is_some()
    }

    /// The form of this site that the request's Host names, when it is exactly one header.
    pub fn form(&self, headers: &HeaderMap) -> Option<HostForm> {
        let mut hosts = headers.get_all(HOST).iter();
        let host = hosts.next()?.to_str().ok()?;

        if hosts.next().is_some() {
            return None;
        }

        if self.public_host.as_deref() == Some(host) {
            return Some(HostForm::Public);
        }

        let port = host
            .strip_prefix(self.label.as_str())?
            .strip_prefix(".localhost:")?;
        let valid = !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());

        valid.then(|| HostForm::Local {
            port: port.to_owned(),
        })
    }

    /// `uri` without the path prefix of the public form; `None` when the prefix is missing.
    #[must_use]
    pub fn strip_prefix(&self, form: &HostForm, uri: &Uri) -> Option<Uri> {
        if matches!(form, HostForm::Local { .. }) {
            return Some(uri.clone());
        }

        uri.path_and_query()
            .and_then(|p| p.as_str().strip_prefix('/')?.strip_prefix(&self.label))
            .filter(|rest| rest.starts_with('/'))
            .and_then(|rest| PathAndQuery::try_from(rest).ok())
            .map(Uri::from)
    }

    /// The origin of this site's pages, as a browser names it.
    ///
    /// # Panics
    ///
    /// Panics for the public form of a site without a public host.
    pub fn origin(&self, form: &HostForm) -> String {
        match form {
            HostForm::Local { port } => format!("http://{}.localhost:{port}", self.label),
            HostForm::Public => {
                let host = self
                    .public_host
                    .as_deref()
                    .expect("all sites of a review have a public host or none has");

                format!("https://{host}")
            }
        }
    }

    /// The URL this site's paths are appended to, without a trailing slash.
    ///
    /// # Panics
    ///
    /// Panics for the public form of a site without a public host.
    pub fn base(&self, form: &HostForm) -> String {
        let origin = self.origin(form);

        match form {
            HostForm::Local { .. } => origin,
            HostForm::Public => format!("{origin}/{}", self.label),
        }
    }

    /// The Content-Security-Policy source that covers this site's files.
    ///
    /// # Panics
    ///
    /// Panics for the public form of a site without a public host.
    pub fn csp_source(&self, form: &HostForm) -> String {
        let base = self.base(form);

        match form {
            HostForm::Local { .. } => base,
            // Without the trailing slash the path would match only itself.
            HostForm::Public => format!("{base}/"),
        }
    }
}

/// What a request may reach.
pub enum Access {
    Forbidden,
    /// `GET /` with the token, which answers the page that sets the cookie.
    TokenPage,
    Granted,
}

/// The review's identity: the site named after its id and the `token` its requests carry.
pub struct Review {
    site: Site,
    token: String,
    cookie: &'static str,
}

impl Review {
    /// Reads the token and the id from the environment variables of these names; `cookie`
    /// names the cookie that carries the token. `REVIEW_PUBLIC_HOST` turns the public form on.
    ///
    /// # Errors
    ///
    /// Fails unless the token is 22 base64url characters and the id 16 lowercase hex characters,
    /// and when the public host is set to anything but a host name.
    pub fn from_env(
        token_name: &str,
        id_name: &str,
        cookie: &'static str,
    ) -> Result<Self, BadSetting> {
        // `check` compares without decoding, which only holds for characters that a URL keeps.
        let token = token_setting(token_name)?;
        let site = Site {
            label: hex_setting(id_name, 16)?,
            public_host: host_setting(PUBLIC_HOST)?,
        };

        Ok(Self {
            site,
            token,
            cookie,
        })
    }

    /// Reads the site of the review's frames: its label from the environment variable
    /// `label_name` and its public host from `REVIEW_PUBLIC_FRAME_HOST`.
    ///
    /// # Errors
    ///
    /// Fails unless the label is 32 lowercase hex characters, and when the public host is set to
    /// anything but a host name or only one of the review's two public hosts is set.
    pub fn frame_from_env(&self, label_name: &str) -> Result<Site, BadSetting> {
        let frame = Site {
            label: hex_setting(label_name, 32)?,
            public_host: host_setting(PUBLIC_FRAME_HOST)?,
        };

        if frame.public_host.is_some() != self.site.public_host.is_some() {
            return Err(BadSetting::Unpaired);
        }

        Ok(frame)
    }

    /// The site the review's page is on.
    pub fn site(&self) -> &Site {
        &self.site
    }

    /// Checks a request head that came to the review's site in `form`, and takes the prefix of
    /// the public form off its path.
    pub fn check(&self, form: &HostForm, parts: &mut Parts) -> Access {
        let Some(uri) = self.site.strip_prefix(form, &parts.uri) else {
            return Access::Forbidden;
        };

        parts.uri = uri;

        let headers = &parts.headers;
        let origin = self.site.origin(form);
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
    pub fn token_page(&self, form: &HostForm, title: &'static str) -> Response {
        let headers = [
            (SET_COOKIE, self.set_cookie(form)),
            (REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
        ];
        let page = format!(
            "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"0;url=./\"><title>{title}</title><a href=\"./\">Open the review</a>\n"
        );

        (headers, Html(page)).into_response()
    }

    /// Names the review in the `Review-Id` header of a response in the public form, by which the
    /// relay knows that the response is this review's.
    pub fn identify(&self, form: &HostForm, headers: &mut HeaderMap) {
        if matches!(form, HostForm::Public) {
            let id = HeaderValue::from_str(&self.site.label).expect("a hex id is plain ASCII");

            headers.insert(HeaderName::from_static("review-id"), id);
        }
    }

    fn set_cookie(&self, form: &HostForm) -> HeaderValue {
        let scope = match form {
            HostForm::Local { .. } => "Path=/".to_owned(),
            HostForm::Public => format!("Path=/{}/; Secure", self.site.label),
        };
        let cookie = format!(
            "{}={}; HttpOnly; SameSite=Strict; {scope}",
            self.cookie, self.token
        );

        HeaderValue::try_from(cookie)
            .expect("the cookie's name and a base64url token are plain ASCII")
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

    const PUBLIC: &str = "review.example";

    fn review(public_host: Option<&str>) -> Review {
        Review {
            site: Site {
                label: "id".into(),
                public_host: public_host.map(str::to_owned),
            },
            token: "tok".into(),
            cookie: "dr",
        }
    }

    fn parts(uri: &str, headers: &[(&str, &str)]) -> Parts {
        let mut request = Request::builder().uri(uri);

        for (name, value) in headers {
            request = request.header(*name, *value);
        }

        request.body(()).unwrap().into_parts().0
    }

    fn check(cookie: &str) -> Access {
        let review = review(None);
        let cookie = format!("{cookie}=tok");
        let mut parts = parts("/x", &[("host", "id.localhost:1234"), ("cookie", &cookie)]);
        let form = review.site.form(&parts.headers).unwrap();

        review.check(&form, &mut parts)
    }

    #[test]
    fn cookie_name_matches_exactly() {
        assert!(matches!(check("dr"), Access::Granted));

        for name in ["drx", "xdr", "hr"] {
            assert!(matches!(check(name), Access::Forbidden), "{name}");
        }
    }

    #[test]
    fn the_public_form_needs_exactly_the_public_host() {
        let form = |public_host, headers: &[(&str, &str)]| {
            review(public_host).site.form(&parts("/", headers).headers)
        };

        assert!(matches!(
            form(Some(PUBLIC), &[("host", PUBLIC)]),
            Some(HostForm::Public)
        ));
        assert!(matches!(
            form(Some(PUBLIC), &[("host", "id.localhost:1")]),
            Some(HostForm::Local { port }) if port == "1"
        ));
        assert!(form(None, &[("host", PUBLIC)]).is_none());
        assert!(form(Some(PUBLIC), &[("host", PUBLIC), ("host", PUBLIC)]).is_none());

        for host in [
            "",
            "review.example:443",
            "x.review.example",
            "review.example.",
        ] {
            assert!(form(Some(PUBLIC), &[("host", host)]).is_none(), "{host}");
        }
    }

    #[test]
    fn the_public_form_loses_exactly_its_prefix() {
        let site = review(Some(PUBLIC)).site;

        for (uri, stripped) in [
            ("/id/", Some("/")),
            ("/id/?t=tok", Some("/?t=tok")),
            ("/id/a/b%2Fc?x=/id/", Some("/a/b%2Fc?x=/id/")),
            ("/id//evil.example/x", Some("//evil.example/x")),
            ("http://evil.example/id/x", Some("/x")),
            ("/", None),
            ("/id", None),
            ("/id?t=tok", None),
            ("/idx/", None),
            ("//id/", None),
            ("/other/id/", None),
            ("*", None),
        ] {
            let parsed: Uri = uri.parse().unwrap();
            let result = site.strip_prefix(&HostForm::Public, &parsed);

            assert_eq!(result, stripped.map(|s| s.parse().unwrap()), "{uri}");
        }
    }
}
