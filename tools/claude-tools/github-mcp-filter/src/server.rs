//! The connection to GitHub's MCP server, of which the filter is a client with ids of its own.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::{self, Instant};

use crate::protocol::{Line, Lines, VERSION, strict, write_line};

const MAX_LINE: usize = 4 << 20;
const QUEUE: usize = 32;
// systemd accepts a connection before it starts the server, and closes it when that fails.
const NOT_STARTED: &str = "the GitHub server on the host did not start; its token file may be \
    missing or wrong, see journalctl --user -u 'claude-github-server@*'";

type Answer = Map<String, Value>;
/// The calls that wait for an answer, by the filter's own id; `None` once the connection is gone.
type Waiting = Arc<Mutex<Option<HashMap<u64, oneshot::Sender<Answer>>>>>;

/// GitHub's MCP server behind its socket, connected at the first call and again after it went away.
pub(crate) struct Server {
    socket: PathBuf,
    link: AsyncMutex<Option<Arc<Link>>>,
}

impl Server {
    pub(crate) fn new(socket: PathBuf) -> Self {
        Self {
            socket,
            link: AsyncMutex::new(None),
        }
    }

    /// Sends one request, with `params` in JSON, and returns the answer's message, which has a
    /// `result` or an `error`. A call dropped before its answer is cancelled at the server; none is
    /// ever sent twice. A connection that stayed silent during a call until `deadline` is given up.
    pub(crate) async fn call(
        &self,
        method: &str,
        params: String,
        deadline: Instant,
    ) -> Result<Answer, String> {
        let late = || "GitHub's MCP server did not answer in time".to_owned();
        let link = time::timeout_at(deadline, self.link())
            .await
            .map_err(|_| late())??;
        let received = link.received.load(Ordering::Relaxed);

        if let Ok(answer) = time::timeout_at(deadline, link.call(method, params)).await {
            return answer;
        }

        if link.received.load(Ordering::Relaxed) == received {
            link.give_up();
        }

        Err(late())
    }

    async fn link(&self) -> Result<Arc<Link>, String> {
        let mut current = self.link.lock().await;

        if let Some(link) = current.as_ref().filter(|link| link.is_open()) {
            return Ok(Arc::clone(link));
        }

        *current = None;

        let conn = UnixStream::connect(&self.socket)
            .await
            .map_err(|e| format!("GitHub's MCP server cannot be reached: {e}"))?;
        let link = Arc::new(Link::open(conn).await?);

        *current = Some(Arc::clone(&link));

        Ok(link)
    }
}

struct Link {
    lines: mpsc::Sender<String>,
    /// How many lines the server has sent.
    received: Arc<AtomicU64>,
    waiting: Waiting,
    next_id: AtomicU64,
    /// Ends the task, which reads and writes the connection.
    close: AbortHandle,
    /// Ends the task with the link.
    _task: JoinSet<()>,
}

impl Link {
    async fn open(conn: UnixStream) -> Result<Self, String> {
        let (read, write) = conn.into_split();
        let (lines, queue) = mpsc::channel(QUEUE);
        let waiting: Waiting = Arc::new(Mutex::new(Some(HashMap::new())));
        let answers = Arc::clone(&waiting);
        let received = Arc::new(AtomicU64::new(0));
        let count = Arc::clone(&received);
        let mut task = JoinSet::new();

        let close = task.spawn(async move {
            tokio::select! {
                () = receive(read, &answers, &count) => {}
                // The calls learn of a failed write from the connection that closes.
                _ = send(write, queue) => {}
            }

            answers.lock().expect("no holder panics").take();
        });

        let link = Self {
            lines,
            received,
            waiting,
            next_id: AtomicU64::new(1),
            close,
            _task: task,
        };
        let hello = json!({
            "protocolVersion": VERSION,
            "capabilities": {},
            "clientInfo": {"name": "github-mcp-filter", "version": env!("CARGO_PKG_VERSION")},
        });
        let answer = link
            .call("initialize", hello.to_string())
            .await
            .map_err(|_| NOT_STARTED)?;

        if answer
            .get("result")
            .is_none_or(|result| result["protocolVersion"] != VERSION)
        {
            return Err(format!("GitHub's MCP server refused version {VERSION}"));
        }

        link.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.into())
            .await?;

        Ok(link)
    }

    fn is_open(&self) -> bool {
        self.waiting.lock().expect("no holder panics").is_some()
    }

    /// Closes the connection and ends the calls that wait on it; the next one opens a new one.
    fn give_up(&self) {
        self.waiting.lock().expect("no holder panics").take();
        self.close.abort();
    }

    async fn write(&self, message: String) -> Result<(), String> {
        self.lines.send(message).await.map_err(|_| gone())
    }

    async fn call(&self, method: &str, params: String) -> Result<Answer, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();

        self.waiting
            .lock()
            .expect("no holder panics")
            .as_mut()
            .ok_or_else(gone)?
            .insert(id, answer);

        let _pending = Pending { link: self, id };

        self.write(request(id, method, params)).await?;

        answered.await.map_err(|_| gone())
    }
}

/// A call that waits; dropped without an answer, it is cancelled at the server.
struct Pending<'a> {
    link: &'a Link,
    id: u64,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        let unanswered = self
            .link
            .waiting
            .lock()
            .expect("no holder panics")
            .as_mut()
            .and_then(|waiting| waiting.remove(&self.id));

        if unanswered.is_some() {
            // Nothing depends on it: without the cancellation, the late answer is dropped.
            let _ = self.link.lines.try_send(format!(
                r#"{{"jsonrpc":"2.0","method":"notifications/cancelled","params":{{"requestId":{}}}}}"#,
                self.id
            ));
        }
    }
}

/// The line of a request. It takes `params`, so that a waiting call does not keep them.
fn request(id: u64, method: &str, params: String) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#)
}

fn gone() -> String {
    "the connection to GitHub's MCP server ended before the answer, or the answer was over 4 MiB"
        .into()
}

async fn send(mut conn: OwnedWriteHalf, mut queue: mpsc::Receiver<String>) -> io::Result<()> {
    while let Some(message) = queue.recv().await {
        write_line(&mut conn, &message).await?;
    }

    Ok(())
}

/// Hands each answer to its call and drops every other message. It returns when the connection
/// ends, or at a line that is too long or no JSON, since the call it answers cannot be told then.
async fn receive(conn: OwnedReadHalf, waiting: &Waiting, received: &AtomicU64) {
    let mut lines = Lines::new(conn, MAX_LINE);

    while let Ok(Some(Line::Whole(line))) = lines.next().await {
        received.fetch_add(1, Ordering::Relaxed);

        let Ok(message) = strict(&line) else {
            return;
        };
        let Value::Object(message) = message else {
            continue;
        };
        let Some(id) = message.get("id").and_then(Value::as_u64) else {
            continue;
        };

        if message.contains_key("method") {
            continue;
        }

        let call = waiting
            .lock()
            .expect("no holder panics")
            .as_mut()
            .and_then(|waiting| waiting.remove(&id));

        if let Some(call) = call {
            // The call may have been dropped in between.
            let _ = call.send(message);
        }
    }
}
