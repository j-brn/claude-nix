//! The client of the proxy that adds the token and passes the requests to GitHub.

use std::error::Error;
use std::fmt;
use std::num::NonZeroU64;
use std::path::PathBuf;
use std::time::Duration;

use host_service::json_string;
use http_body_util::{Empty, Limited};
use hyper::Request;
use hyper::body::Bytes;
use hyper::client::conn::http1;
use hyper::header::{ACCEPT, ACCEPT_ENCODING, HOST, USER_AGENT};
use hyper_util::rt::TokioIo;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::net::UnixStream;
use tokio::time;

use crate::protocol::strict;
use crate::repository::{CommitSha, Repository};

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_RESPONSE: usize = 4 << 20;
// Each run repeats the commit's whole message, so a full page has to stay below MAX_RESPONSE.
const PER_PAGE: usize = 50;
const MAX_PAGES: usize = 6;
const MAX_MESSAGE: usize = 200;
/// How many entries of a list are read at most.
pub(crate) const MAX_ENTRIES: usize = PER_PAGE * MAX_PAGES;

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

/// Reads an answer, or an entry of one, as `T`.
pub(crate) fn read<T: DeserializeOwned>(entry: Value) -> Result<T, RequestError> {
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
    pub(crate) async fn run(
        &self,
        repository: &Repository,
        id: NonZeroU64,
    ) -> Result<Value, RequestError> {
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
            let mut answer = self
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

    async fn get(&self, path: &str) -> Result<Value, RequestError> {
        let (status, data) = time::timeout(TIMEOUT, self.send(path))
            .await
            .unwrap_or_else(|_| Err("no answer in time".into()))
            .map_err(|e| RequestError::Failed(e.to_string()))?;
        let answer = strict(&data);

        if status != 200 {
            let message = answer.ok().and_then(|answer| {
                let message = answer.get("message")?.as_str()?;

                Some(message.chars().take(MAX_MESSAGE).collect())
            });

            return Err(RequestError::Status {
                status,
                message: message.unwrap_or_default(),
            });
        }

        answer.map_err(|e| RequestError::Failed(e.to_string()))
    }

    async fn send(&self, path: &str) -> Result<(u16, Bytes), Box<dyn Error + Send + Sync>> {
        use http_body_util::BodyExt;

        let request = Request::get(path)
            .header(HOST, "api.github.com")
            .header(USER_AGENT, "github-mcp-filter")
            .header(ACCEPT, "application/vnd.github+json")
            .header(ACCEPT_ENCODING, "identity")
            .header("x-github-api-version", "2022-11-28")
            .body(Empty::<Bytes>::new())?;
        let conn = UnixStream::connect(&self.proxy).await?;
        let (mut sender, conn) = http1::handshake(TokioIo::new(conn)).await?;

        tokio::spawn(conn);

        let (parts, body) = sender.send_request(request).await?.into_parts();
        let data = Limited::new(body, MAX_RESPONSE).collect().await?;

        Ok((parts.status.as_u16(), data.to_bytes()))
    }
}
