//! The client of the proxy that adds the token and passes the requests to GitHub.

use std::error::Error;
use std::fmt;
use std::num::NonZeroU64;
use std::path::PathBuf;
use std::time::Duration;

use host_service::json_string;
use http_body_util::{Full, Limited};
use hyper::body::Bytes;
use hyper::client::conn::http1::{self, SendRequest};
use hyper::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_LENGTH, HOST, USER_AGENT};
use hyper::http::request::Builder;
use hyper::{Method, Request};
use hyper_util::rt::TokioIo;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::net::UnixStream;
use tokio::time;

use crate::protocol::strict;
use crate::repository::{CommitSha, GitRef, Repository};

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_RESPONSE: usize = 4 << 20;
// Each run repeats the commit's whole message, so a full page has to stay below MAX_RESPONSE.
const PER_PAGE: usize = 50;
const MAX_PAGES: usize = 6;
const MAX_MESSAGE: usize = 200;
/// How many entries of a list are read at most.
pub(crate) const MAX_ENTRIES: usize = PER_PAGE * MAX_PAGES;

type Problem = Box<dyn Error + Send + Sync>;

/// Why a request to GitHub gave no answer to use.
#[derive(Debug)]
pub(crate) enum RequestError {
    /// GitHub, or the proxy, answered with another status than 200.
    Status {
        status: u16,
        message: String,
    },
    Failed(String),
}

impl RequestError {
    fn status(status: u16, data: &[u8]) -> Self {
        let message = strict(data).ok().and_then(|answer| {
            let message = answer.get("message")?.as_str()?;

            Some(message.chars().take(MAX_MESSAGE).collect())
        });

        Self::Status {
            status,
            message: message.unwrap_or_default(),
        }
    }

    /// Whether the same request may succeed later. Over its rate limit, GitHub answers 429, or 403
    /// with a message that says so.
    pub(crate) fn is_transient(&self) -> bool {
        match self {
            Self::Status {
                status: 403,
                message,
            } => message.to_ascii_lowercase().contains("rate limit"),
            Self::Status { status, .. } => matches!(status, 429 | 500..),
            Self::Failed(_) => true,
        }
    }
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Status { status, message } => {
                write!(f, "GitHub answered {status} {}", json_string(message))
            }
            Self::Failed(reason) => write!(f, "the request failed: {reason}"),
        }
    }
}

/// A request that changes something on GitHub.
pub(crate) struct Write {
    pub(crate) method: Method,
    pub(crate) path: String,
    pub(crate) body: String,
}

/// Why a [`Write`] has no good answer.
#[derive(Debug)]
pub(crate) enum WriteError {
    NotSent(String),
    Refused(RequestError),
    /// GitHub may have done it.
    Unknown(String),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::NotSent(reason) => write!(f, "not sent: {reason}"),
            Self::Refused(error) => error.fmt(f),
            Self::Unknown(reason) => write!(
                f,
                "outcome unknown; look at GitHub before you try again ({reason})"
            ),
        }
    }
}

/// Reads an answer, or an entry of one, as `T`.
fn read<T: DeserializeOwned>(entry: Value) -> Result<T, RequestError> {
    serde_json::from_value(entry).map_err(|e| RequestError::Failed(e.to_string()))
}

/// A list of GitHub, of which at most [`MAX_ENTRIES`] are read.
pub(crate) struct Listed<T> {
    pub(crate) entries: Vec<T>,
    pub(crate) cut: bool,
}

/// GitHub's REST API behind the proxy's socket.
pub(crate) struct GitHub {
    proxy: PathBuf,
}

impl GitHub {
    pub(crate) fn new(proxy: PathBuf) -> Self {
        Self { proxy }
    }

    /// The workflow run `id`.
    pub(crate) async fn run<T: DeserializeOwned>(
        &self,
        repository: &Repository,
        id: NonZeroU64,
    ) -> Result<T, RequestError> {
        self.get(&format!("/repos/{repository}/actions/runs/{id}"))
            .await
    }

    /// The workflow runs of the commit `sha`.
    pub(crate) async fn runs<T: DeserializeOwned>(
        &self,
        repository: &Repository,
        sha: &CommitSha,
    ) -> Result<Listed<T>, RequestError> {
        let path = format!("/repos/{repository}/actions/runs?head_sha={sha}&");

        self.list(&path, "workflow_runs").await
    }

    /// The jobs of the latest attempt of the workflow run `id`.
    pub(crate) async fn jobs<T: DeserializeOwned>(
        &self,
        repository: &Repository,
        id: u64,
    ) -> Result<Listed<T>, RequestError> {
        let path = format!("/repos/{repository}/actions/runs/{id}/jobs?");

        self.list(&path, "jobs").await
    }

    async fn list<T: DeserializeOwned>(
        &self,
        path: &str,
        key: &str,
    ) -> Result<Listed<T>, RequestError> {
        let mut entries = Vec::new();

        for page in 1..=MAX_PAGES {
            let mut answer: Value = self
                .get(&format!("{path}per_page={PER_PAGE}&page={page}"))
                .await?;
            let Some(Value::Array(found)) = answer.get_mut(key).map(Value::take) else {
                return Err(RequestError::Failed(format!("the answer has no {key}")));
            };
            let last = found.len() < PER_PAGE;

            // Each page is reduced at once to what `T` keeps, which is a small part of it.
            for entry in found {
                entries.push(read(entry)?);
            }

            if last {
                return Ok(Listed {
                    entries,
                    cut: false,
                });
            }
        }

        Ok(Listed { entries, cut: true })
    }

    /// The pull request `number`.
    pub(crate) async fn pull<T: DeserializeOwned>(
        &self,
        repository: &Repository,
        number: NonZeroU64,
    ) -> Result<T, RequestError> {
        self.get(&format!("/repos/{repository}/pulls/{number}"))
            .await
    }

    /// The commit that `git_ref` points to now.
    pub(crate) async fn commit<T: DeserializeOwned>(
        &self,
        repository: &Repository,
        git_ref: &GitRef,
    ) -> Result<T, RequestError> {
        self.get(&format!("/repos/{repository}/commits/{git_ref}"))
            .await
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, RequestError> {
        let answer = async {
            let request = request(Method::GET, path).body(Full::default())?;

            exchange(self.connect().await?, request).await
        };
        let (status, data) = time::timeout(TIMEOUT, answer)
            .await
            .unwrap_or_else(|_| Err("no answer in time".into()))
            .map_err(|e| RequestError::Failed(e.to_string()))?;

        if status != 200 {
            return Err(RequestError::status(status, &data));
        }

        strict(&data)
            .and_then(serde_json::from_value)
            .map_err(|e| RequestError::Failed(e.to_string()))
    }

    /// Sends `write` once, if `check` still passes right before that, and returns GitHub's answer,
    /// which is null when it is empty. The connection and the answer may take `limit` each.
    pub(crate) async fn write(
        &self,
        write: Write,
        limit: Duration,
        check: impl FnOnce() -> Result<(), &'static str>,
    ) -> Result<Value, WriteError> {
        let body = Bytes::from(write.body);
        let request = request(write.method, &write.path)
            .header(CONTENT_LENGTH, body.len())
            .body(Full::new(body))
            .map_err(|e| WriteError::NotSent(e.to_string()))?;
        let sender = time::timeout(limit, self.connect())
            .await
            .unwrap_or_else(|_| Err("no connection in time".into()))
            .map_err(|e| WriteError::NotSent(e.to_string()))?;

        check().map_err(|reason| WriteError::NotSent(reason.into()))?;

        let (status, data) = time::timeout(limit, exchange(sender, request))
            .await
            .unwrap_or_else(|_| Err("no answer in time".into()))
            .map_err(|e| WriteError::Unknown(e.to_string()))?;

        match status {
            200 | 201 | 202 | 204 if data.is_empty() => Ok(Value::Null),
            200 | 201 | 202 | 204 => {
                strict(&data).map_err(|e| WriteError::Unknown(format!("unreadable answer: {e}")))
            }
            300..=499 => Err(WriteError::Refused(RequestError::status(status, &data))),
            // The proxy also answers 502 when it lost the connection after it sent the request.
            _ => Err(WriteError::Unknown(
                RequestError::status(status, &data).to_string(),
            )),
        }
    }

    async fn connect(&self) -> Result<SendRequest<Full<Bytes>>, Problem> {
        let conn = UnixStream::connect(&self.proxy).await?;
        let (sender, conn) = http1::handshake(TokioIo::new(conn)).await?;

        tokio::spawn(conn);

        Ok(sender)
    }
}

fn request(method: Method, path: &str) -> Builder {
    Request::builder()
        .method(method)
        .uri(path)
        .header(HOST, "api.github.com")
        .header(USER_AGENT, "github-mcp-filter")
        .header(ACCEPT, "application/vnd.github+json")
        .header(ACCEPT_ENCODING, "identity")
        .header("x-github-api-version", "2022-11-28")
}

async fn exchange(
    mut sender: SendRequest<Full<Bytes>>,
    request: Request<Full<Bytes>>,
) -> Result<(u16, Bytes), Problem> {
    use http_body_util::BodyExt;

    let (parts, body) = sender.send_request(request).await?.into_parts();
    let data = Limited::new(body, MAX_RESPONSE).collect().await?;

    Ok((parts.status.as_u16(), data.to_bytes()))
}
