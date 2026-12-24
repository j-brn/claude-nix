use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use std::{fs, thread};

use nix::errno::Errno;
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use test_support::{
    Client, Reply, Stderr, bash, connect, install_executable, read_head, start_listening, unique,
    wait_until,
};

const PROXY: &str = env!("CARGO_BIN_EXE_human-review-proxy");
pub(crate) const TOKEN: &str = "abababababababababababababababababababababababababababababababab";
pub(crate) const ID: &str = "0123456789abcdef";
pub(crate) const DIFF: &str = "diff --git a/x b/x\n";
pub(crate) const INDEX: &str =
    "<!doctype html><html><head><title>t</title></head><body></body></html>";

const FAKE_NODE: &str = r#"#!@bash@
index=$1
shift
if [[ $# -ne 8 || $1 != --host || $2 != 127.0.0.1 || $3 != --port || $5 != --no-open || $6 != --keep-alive || $7 != --clean || $8 != - ]]; then
  echo "fake node: unexpected arguments: $*" >&2
  exit 2
fi
cat > "${index%/*}/stdin"
echo child-stdout
echo child-stderr >&2
source "$index"
"#;

pub(crate) const DIFFIT: &str =
    r#"printf '\n difit server started on http://127.0.0.1:%s\n' "$4"; exec sleep 1000"#;

const COMMENTS: &str = r#"{"version":3,"threads":[
{"id":"a","filePath":"src/a.rs","createdAt":"x","updatedAt":"x","position":{"side":"new","line":12},"codeSnapshot":{"content":"let a = 1;"},"messages":[{"id":"m1","body":"why?"},{"id":"m2","body":"ok"}]},
{"id":"b","filePath":"b.md","createdAt":"x","updatedAt":"x","position":{"side":"old","line":{"start":3,"end":5}},"messages":[{"id":"m3","body":"drop"}]}
]}"#;

pub(crate) struct Seen {
    pub(crate) path: String,
    pub(crate) headers: BTreeMap<String, String>,
    pub(crate) body: String,
}

/// The fake difit: answers the page, an event stream, the comments and anything else.
pub(crate) struct Upstream {
    pub(crate) port: u16,
    pub(crate) seen: Mutex<Vec<Seen>>,
    pub(crate) streams: AtomicUsize,
}

impl Upstream {
    fn serve() -> Arc<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let upstream = Arc::new(Self {
            port: listener.local_addr().unwrap().port(),
            seen: Mutex::new(Vec::new()),
            streams: AtomicUsize::new(0),
        });
        let server = Arc::clone(&upstream);

        thread::spawn(move || {
            for conn in listener.incoming() {
                let server = Arc::clone(&server);

                thread::spawn(move || server.answer(conn.unwrap()));
            }
        });

        upstream
    }

    fn answer(&self, conn: TcpStream) {
        let mut reader = BufReader::new(&conn);
        let Some((first, headers)) = read_head(&mut reader) else {
            return;
        };
        let path = first.split(' ').nth(1).unwrap().to_string();
        let length = headers
            .get("content-length")
            .map_or(0, |l| l.parse().unwrap());
        let mut body = vec![0; length];

        reader.read_exact(&mut body).unwrap();

        if headers.get("transfer-encoding").map(String::as_str) == Some("chunked") {
            loop {
                let mut size = String::new();

                reader.read_line(&mut size).unwrap();

                let size = usize::from_str_radix(size.trim_end(), 16).unwrap();
                let mut chunk = vec![0; size + 2];

                reader.read_exact(&mut chunk).unwrap();
                body.extend_from_slice(&chunk[..size]);

                if size == 0 {
                    break;
                }
            }
        }

        self.seen.lock().unwrap().push(Seen {
            path: path.clone(),
            headers,
            body: String::from_utf8(body).unwrap(),
        });

        match path.as_str() {
            "/" => reply(&conn, "text/html", INDEX),
            "/api/heartbeat" => self.stream(&conn),
            "/api/comments-json" => reply(&conn, "application/json", COMMENTS),
            "/policy" => {
                let head = "HTTP/1.1 200 OK\r\nContent-Security-Policy: default-src *\r\nReferrer-Policy: unsafe-url\r\nCache-Control: public, max-age=60\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";

                (&conn).write_all(head.as_bytes()).unwrap();
            }
            _ => reply(&conn, "text/plain", "ok"),
        }
    }

    fn stream(&self, mut conn: &TcpStream) {
        self.streams.fetch_add(1, Ordering::SeqCst);

        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\nAccess-Control-Allow-Origin: *\r\nTransfer-Encoding: chunked\r\n\r\n";
        let mut event = "data: connected\n\n";
        let mut open = conn.write_all(head.as_bytes()).is_ok();

        while open {
            open = conn
                .write_all(format!("{:x}\r\n{event}\r\n", event.len()).as_bytes())
                .is_ok();
            thread::sleep(Duration::from_millis(50));
            event = "data: heartbeat\n\n";
        }

        self.streams.fetch_sub(1, Ordering::SeqCst);
    }

    pub(crate) fn last(&self, path: &str) -> Seen {
        let mut seen = self.seen.lock().unwrap();
        let index = seen.iter().rposition(|s| s.path == path).unwrap();

        seen.remove(index)
    }
}

fn reply(mut conn: &TcpStream, content_type: &str, body: &str) {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: http://localhost:*\r\nAccess-Control-Allow-Methods: GET, POST, PUT, DELETE, OPTIONS\r\nConnection: close\r\n\r\n",
        body.len()
    );

    conn.write_all(format!("{head}{body}").as_bytes()).unwrap();
}

/// A proxy started for one test, with its output collected on background threads.
pub(crate) struct Review {
    pub(crate) child: Child,
    pub(crate) port: u16,
    pub(crate) upstream: Arc<Upstream>,
    pub(crate) dir: PathBuf,
    stdout: Option<JoinHandle<String>>,
    stderr: Stderr,
}

impl Review {
    pub(crate) fn start(index: &str) -> Self {
        Self::start_with(index, &[])
    }

    pub(crate) fn start_with(index: &str, env: &[(&str, &str)]) -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(unique("human-review-proxy"));
        let upstream = Upstream::serve();

        fs::create_dir_all(&dir).unwrap();
        install_executable(
            &dir.join("node"),
            &FAKE_NODE.replace("@bash@", &bash().to_string_lossy()),
        );
        fs::write(dir.join("index.js"), index).unwrap();
        fs::write(dir.join("review.diff"), DIFF).unwrap();

        let mut command = Command::new(PROXY);

        command
            .arg(dir.join("node"))
            .arg(dir.join("index.js"))
            .env("HR_TOKEN", TOKEN)
            .env("HR_ID", ID)
            .env("HR_PORT", "0")
            .env("HR_UPSTREAM_PORT", upstream.port.to_string())
            .env("HR_DIFF", dir.join("review.diff"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped());

        let (mut child, port, stderr) = start_listening(&mut command, "human-review-proxy", env);
        let mut out = child.stdout.take().unwrap();
        let stdout = thread::spawn(move || {
            let mut text = String::new();

            out.read_to_string(&mut text).unwrap();
            text
        });

        Self {
            child,
            port,
            upstream,
            dir,
            stdout: Some(stdout),
            stderr,
        }
    }

    pub(crate) fn stderr(&self) -> String {
        self.stderr.text()
    }

    pub(crate) fn host(&self) -> String {
        format!("{ID}.localhost:{}", self.port)
    }

    fn client(&self) -> Client {
        Client {
            port: self.port,
            headers: vec![
                ("Host", self.host()),
                ("Cookie", format!("other=1; hr={TOKEN}")),
            ],
            content_type: Some("application/x-www-form-urlencoded"),
        }
    }

    /// The bytes of a request with the review's Host and cookie, unless `headers` replaces them;
    /// an empty value leaves the header out.
    pub(crate) fn raw_request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> String {
        self.client().raw_request(method, path, headers, body)
    }

    pub(crate) fn connect(&self) -> TcpStream {
        connect(self.port)
    }

    pub(crate) fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Reply {
        self.client().request(method, path, headers, body)
    }

    pub(crate) fn get(&self, path: &str, headers: &[(&str, &str)]) -> Reply {
        self.request("GET", path, headers, "")
    }

    pub(crate) fn finish(&self, form: &str) -> Reply {
        self.request("POST", "/__hr/finish", &[], form)
    }

    /// Opens `/api/heartbeat` and returns the connection once a heartbeat followed the first event.
    pub(crate) fn heartbeat(&self) -> (TcpStream, String) {
        let mut conn = self.connect();
        let mut data = Vec::new();
        let mut chunk = [0; 4096];

        conn.write_all(
            self.raw_request("GET", "/api/heartbeat", &[], "")
                .as_bytes(),
        )
        .unwrap();

        while !String::from_utf8_lossy(&data).contains("data: heartbeat") {
            let n = match conn.read(&mut chunk) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                read => read.unwrap(),
            };

            assert!(n > 0, "the stream ended early");
            data.extend(&chunk[..n]);
        }

        (conn, String::from_utf8(data).unwrap())
    }

    pub(crate) fn signal(&self, signal: Signal) {
        match kill(Pid::from_raw(self.child.id() as i32), signal) {
            // The proxy may have ended the review on its own already.
            Ok(()) | Err(Errno::ESRCH) => {}
            Err(e) => panic!("signalling the proxy: {e}"),
        }
    }

    /// Waits up to 10 seconds for the proxy to exit and its stderr to close, and returns its
    /// status and stdout.
    pub(crate) fn wait(&mut self) -> (ExitStatus, String) {
        let mut status = None;

        assert!(
            wait_until(
                || {
                    status = self.child.try_wait().unwrap();
                    status.is_some()
                },
                10
            ),
            "the proxy did not exit"
        );

        // The exit can be seen before the reader has taken the last lines off the pipe.
        let stderr = self.stderr.take_reader();

        assert!(
            wait_until(|| stderr.is_finished(), 10),
            "stderr stayed open"
        );
        stderr.join().unwrap();

        (status.unwrap(), self.stdout.take().unwrap().join().unwrap())
    }
}

impl Drop for Review {
    fn drop(&mut self) {
        // SIGTERM rather than kill, so the proxy takes its fake difit along.
        if let Ok(None) = self.child.try_wait() {
            let _ = kill(Pid::from_raw(self.child.id() as i32), Signal::SIGTERM);
            let _ = self.child.wait();
        }

        let _ = fs::remove_dir_all(&self.dir);
    }
}
