//! The review's result: the verdict and difit's comments, written as one line to stdout.

use std::io::{self, Write};
use std::str;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, ensure};
use axum::body::Body;
use axum::http::header::CONNECTION;
use axum::http::{HeaderValue, Request, StatusCode};
use axum::response::Response;
use http_body_util::{BodyExt, Limited};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;
use tokio::time;

use crate::difit::{FINISHING, exit, fail};
use crate::http::{HTML, TEXT, page, send};
use review_access::{HostForm, values};

const DONE_PAGE: &str = include_str!("done.html");
const MAX_FORM: usize = 4096;
const MAX_COMMENTS: usize = 64 << 20;
const BEACON_MARGIN: Duration = Duration::from_millis(300);
const PUBLIC_BEACON_MARGIN: Duration = Duration::from_secs(2);
const COMMENTS_TIMEOUT: Duration = Duration::from_secs(5);

/// Resolves once the connection that carries a request has ended.
pub(crate) type OnClose = Arc<Mutex<Option<oneshot::Receiver<()>>>>;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum Verdict {
    Approve,
    Feedback,
    #[serde(rename = "none")]
    Stopped,
}

#[derive(Deserialize)]
struct Comments {
    threads: Vec<DifitThread>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DifitThread {
    file_path: String,
    position: Position,
    code_snapshot: Option<Snapshot>,
    messages: Vec<Message>,
}

#[derive(Deserialize)]
struct Position {
    side: String,
    line: Value,
}

#[derive(Deserialize)]
struct Snapshot {
    content: String,
}

#[derive(Deserialize)]
struct Message {
    body: String,
}

#[derive(Serialize)]
struct Outcome {
    verdict: Verdict,
    threads: Vec<Thread>,
}

#[derive(Serialize)]
struct Thread {
    file: String,
    side: String,
    line: Value,
    snapshot: Option<String>,
    comments: Vec<String>,
}

impl From<DifitThread> for Thread {
    fn from(thread: DifitThread) -> Self {
        Self {
            file: thread.file_path,
            side: thread.position.side,
            line: thread.position.line,
            snapshot: thread.code_snapshot.map(|s| s.content),
            comments: thread.messages.into_iter().map(|m| m.body).collect(),
        }
    }
}

/// Ends the review with the verdict in the form `body`, once its connection has closed.
pub(crate) async fn finish(
    port: u16,
    body: Body,
    on_close: OnClose,
    host_form: &HostForm,
) -> Response {
    let Ok(body) = Limited::new(body, MAX_FORM).collect().await else {
        return page(StatusCode::PAYLOAD_TOO_LARGE, TEXT, "the form is too large");
    };
    let body = body.to_bytes();
    let verdict = match values(str::from_utf8(&body).unwrap_or_default(), "verdict").as_slice() {
        ["approve"] => Verdict::Approve,
        ["feedback"] => Verdict::Feedback,
        _ => {
            return page(
                StatusCode::BAD_REQUEST,
                TEXT,
                "verdict must be approve or feedback",
            );
        }
    };

    if FINISHING.swap(true, Ordering::SeqCst) {
        return page(StatusCode::CONFLICT, TEXT, "the review was already sent");
    }

    let on_close = on_close
        .lock()
        .expect("no holder of this lock panics")
        .take()
        .expect("FINISHING lets only one finish through");
    let (reply, sent) = oneshot::channel();
    // Margin for the comments the page sends with sendBeacon while it unloads.
    let margin = match host_form {
        HostForm::Local { .. } => BEACON_MARGIN,
        HostForm::Public => PUBLIC_BEACON_MARGIN,
    };

    // Its own task, so a tab closed mid-request does not cancel the result. The line is written
    // once the connection is done, so exiting cannot cut off the page.
    tokio::spawn(async move {
        time::sleep(margin).await;

        let line = outcome(port, verdict).await;

        // The tab may be gone already.
        let _ = reply.send(line.is_ok());
        // An error only means the connection is done, which is what this waits for.
        let _ = on_close.await;

        match line {
            Ok(line) => emit(&line),
            Err(e) => fail(&format!("could not collect the comments: {e:#}")),
        }
    });

    let mut response = match sent.await {
        Ok(true) => page(StatusCode::OK, HTML, DONE_PAGE),
        _ => page(
            StatusCode::BAD_GATEWAY,
            TEXT,
            "could not collect the comments",
        ),
    };

    response
        .headers_mut()
        .insert(CONNECTION, HeaderValue::from_static("close"));

    response
}

/// Ends the review without a verdict.
pub(crate) async fn stop(port: u16) {
    // A finish in progress writes the line.
    if FINISHING.swap(true, Ordering::SeqCst) {
        return;
    }

    match outcome(port, Verdict::Stopped).await {
        Ok(line) => emit(&line),
        Err(e) => fail(&format!("could not collect the comments: {e:#}")),
    }
}

async fn outcome(port: u16, verdict: Verdict) -> Result<String> {
    let request = Request::get("/api/comments-json").body(Body::empty())?;
    let data = time::timeout(COMMENTS_TIMEOUT, async {
        let response = send(port, request).await?;

        ensure!(
            response.status() == StatusCode::OK,
            "difit answered {}",
            response.status()
        );

        let data = Limited::new(response.into_body(), MAX_COMMENTS)
            .collect()
            .await
            .map_err(|e| anyhow!(e))?;

        Ok(data.to_bytes())
    })
    .await
    .context("difit did not answer within 5 s")??;
    let comments: Comments = serde_json::from_slice(&data)?;
    let outcome = Outcome {
        verdict,
        threads: comments.threads.into_iter().map(Thread::from).collect(),
    };

    Ok(serde_json::to_string(&outcome)?)
}

// The result line is the only output on stdout.
fn emit(line: &str) -> ! {
    let mut stdout = io::stdout().lock();

    if writeln!(stdout, "{line}")
        .and_then(|()| stdout.flush())
        .is_err()
    {
        fail("could not write the result to stdout");
    }

    exit(0)
}
