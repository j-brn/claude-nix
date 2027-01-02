//! The client of the usage service.

use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::net::IpAddr;
use std::path::Path;
use std::str::FromStr;
use std::time::{Duration, Instant};

use ureq::http::header::{AUTHORIZATION, CONTENT_TYPE};
use ureq::http::{HeaderValue, Response, StatusCode, Uri};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, RequestBuilder};
use usage_format::{DayName, Index, MAX_BODY, Machine, TaskIndex};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_TOKEN: u64 = 1024;

/// Why a request had no useful answer.
#[derive(Debug, thiserror::Error)]
pub enum Failure {
    /// The service refused the request, with a status from 400 to 499.
    #[error("the service answered {0}")]
    Refused(StatusCode),
    /// There was no answer, or not one that the service gives.
    #[error("{0}")]
    Unreachable(String),
}

/// The address of the service, without a path.
#[derive(Clone)]
pub struct BaseUrl(String);

/// Why an address was not taken.
#[derive(Debug, thiserror::Error)]
#[error("not an https URL without user, path and query (http is only for a loopback address)")]
pub struct BadUrl;

impl FromStr for BaseUrl {
    type Err = BadUrl;

    fn from_str(text: &str) -> Result<Self, BadUrl> {
        let uri: Uri = text.parse().map_err(|_| BadUrl)?;
        let authority = uri.authority().ok_or(BadUrl)?;
        let host = authority.host().trim_matches(['[', ']']);
        let encrypted = match uri.scheme_str() {
            Some("https") => true,
            Some("http") => {
                let address: Result<IpAddr, _> = host.parse();

                address.is_ok_and(|address| address.is_loopback())
            }
            _ => false,
        };
        let bare = matches!(uri.path(), "" | "/")
            && uri.query().is_none()
            && !text.contains(['#', '@'])
            && !host.is_empty();

        (encrypted && bare)
            .then(|| Self(text.trim_end_matches('/').to_owned()))
            .ok_or(BadUrl)
    }
}

/// Why there is no token. No message repeats any of the content.
#[derive(Debug, thiserror::Error)]
pub enum BadToken {
    /// There is no file.
    #[error("the token file is missing")]
    Missing,
    /// The file is there but cannot be read.
    #[error("the token file is unreadable: {0}")]
    Unreadable(io::Error),
    /// The file holds something else than one line of visible ASCII characters.
    #[error("the token file is malformed")]
    Malformed,
}

/// The secret that names this machine to the service. It has no `Debug`, so that it cannot be
/// printed.
pub struct Token(HeaderValue);

impl Token {
    /// Reads the token, which ends with at most one newline.
    pub fn read(path: &Path) -> Result<Self, BadToken> {
        let mut bytes = Vec::new();

        File::open(path)
            .and_then(|file| file.take(MAX_TOKEN + 2).read_to_end(&mut bytes))
            .map_err(|e| match e.kind() {
                ErrorKind::NotFound => BadToken::Missing,
                _ => BadToken::Unreadable(e),
            })?;

        let token = bytes.strip_suffix(b"\n").unwrap_or(&bytes);

        if !(1..=MAX_TOKEN).contains(&(token.len() as u64))
            || !token.iter().all(u8::is_ascii_graphic)
        {
            return Err(BadToken::Malformed);
        }

        let mut value = HeaderValue::from_bytes(&[b"Bearer ", token].concat())
            .map_err(|_| BadToken::Malformed)?;

        value.set_sensitive(true);

        Ok(Self(value))
    }
}

/// The service, as one machine sees it.
pub struct Service {
    agent: Agent,
    base: BaseUrl,
    token: Token,
    deadline: Instant,
}

impl Service {
    /// The service at `base`, whose answers may take `budget` from now on, all together. Nothing
    /// is sent yet.
    pub fn new(base: BaseUrl, token: Token, budget: Duration) -> Self {
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build()
            .new_agent();

        Self {
            agent,
            base,
            token,
            deadline: Instant::now() + budget,
        }
    }

    /// What the service stores.
    pub fn index(&self) -> Result<Index, Failure> {
        let json = self.get("index")?;

        Index::parse(&json).map_err(|e| Failure::Unreachable(format!("the index: {e}")))
    }

    /// The stored bytes of a day.
    pub fn day(&self, machine: &Machine, day: DayName) -> Result<Vec<u8>, Failure> {
        self.get(&format!("days/{machine}/{day}"))
    }

    /// Stores `json` as this machine's `day`.
    pub fn put_day(&self, day: DayName, json: &[u8]) -> Result<(), Failure> {
        self.put(&format!("days/{day}"), json)
    }

    /// Stores `json` as this machine's limits.
    pub fn put_limits(&self, json: &[u8]) -> Result<(), Failure> {
        self.put("limits", json)
    }

    /// The task days that the service stores of this machine, `None` from a service that knows no
    /// tasks.
    pub fn task_index(&self) -> Result<Option<TaskIndex>, Failure> {
        let json = match self.get("tasks/index") {
            Err(Failure::Refused(StatusCode::NOT_FOUND)) => return Ok(None),
            json => json?,
        };

        TaskIndex::parse(&json)
            .map(Some)
            .map_err(|e| Failure::Unreachable(format!("the task index: {e}")))
    }

    /// Stores `json` as the tasks of this machine's `day`.
    pub fn put_task_day(&self, day: DayName, json: &[u8]) -> Result<(), Failure> {
        self.put(&format!("tasks/{day}"), json)
    }

    /// Stores `json` as the names of this machine's tasks.
    pub fn put_task_names(&self, json: &[u8]) -> Result<(), Failure> {
        self.put("task-names", json)
    }

    fn get(&self, path: &str) -> Result<Vec<u8>, Failure> {
        let request = self
            .agent
            .get(self.url(path))
            .header(AUTHORIZATION, self.token.0.clone());
        let mut answer = checked(self.in_time(request)?.call())?;

        answer
            .body_mut()
            .with_config()
            .limit(MAX_BODY as u64)
            .read_to_vec()
            .map_err(|e| Failure::Unreachable(e.to_string()))
    }

    fn put(&self, path: &str, json: &[u8]) -> Result<(), Failure> {
        let request = self
            .agent
            .put(self.url(path))
            .header(AUTHORIZATION, self.token.0.clone())
            .header(CONTENT_TYPE, "application/json");

        checked(self.in_time(request)?.send(json)).map(|_| ())
    }

    /// Lets `request` take no longer than what is left of the budget.
    fn in_time<B>(&self, request: RequestBuilder<B>) -> Result<RequestBuilder<B>, Failure> {
        let left = self.deadline.saturating_duration_since(Instant::now());

        if left.is_zero() {
            return Err(Failure::Unreachable("the sync took too long".to_owned()));
        }

        // Only requests without a setting of their own load the system's certificates just once.
        if left >= REQUEST_TIMEOUT {
            return Ok(request);
        }

        Ok(request.config().timeout_global(Some(left)).build())
    }

    fn url(&self, path: &str) -> String {
        format!("{}/v1/usage/{path}", self.base.0)
    }
}

fn checked<T>(answer: Result<Response<T>, ureq::Error>) -> Result<Response<T>, Failure> {
    let answer = answer.map_err(|e| Failure::Unreachable(e.to_string()))?;
    let status = answer.status();

    if status.is_success() {
        Ok(answer)
    } else if status.is_client_error() {
        Err(Failure::Refused(status))
    } else {
        Err(Failure::Unreachable(format!(
            "the service answered {status}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn all_requests_share_one_budget() {
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", silent.local_addr().unwrap());
        let token = Token(HeaderValue::from_static("Bearer x"));
        let start = Instant::now();
        let budget = Duration::from_millis(200);
        let service = Service::new(base.parse().unwrap(), token, budget);

        assert!(matches!(service.index(), Err(Failure::Unreachable(_))));
        assert!((budget..REQUEST_TIMEOUT / 2).contains(&start.elapsed()));

        silent.accept().unwrap();
        silent.set_nonblocking(true).unwrap();
        assert!(matches!(
            service.put_limits(b"{}"),
            Err(Failure::Unreachable(_))
        ));
        assert!(silent.accept().is_err());
    }

    #[test]
    fn only_https_or_a_loopback_address_is_an_address() {
        for good in [
            "https://usage.example.com",
            "https://usage.example.com:8443/",
            "http://127.0.0.1:8123",
            "http://[::1]:8123",
        ] {
            assert!(good.parse::<BaseUrl>().is_ok(), "{good}");
        }

        for bad in [
            "",
            "usage.example.com",
            "http://usage.example.com",
            "http://localhost:8123",
            "http://127.0.0.1.example.com",
            "http://127.0.0.1@example.com",
            "http://192.168.0.1",
            "ftp://127.0.0.1",
            "https://user:x@example.com",
            "https://example.com/path",
            "https://example.com?x",
            "https://example.com#x",
        ] {
            assert!(bad.parse::<BaseUrl>().is_err(), "{bad}");
        }
    }
}
