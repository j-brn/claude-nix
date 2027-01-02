use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{env, thread};

use serde_json::{Value, json};
use test_support::{Log, Served, WAIT, listening, read_head, short_socket_dir, unique, wait_until};

pub(crate) const FILTER: &str = env!("CARGO_BIN_EXE_github-mcp-filter");
pub(crate) const UNIT: &str = "claude-jail-test";

/// One side of a connection that carries a JSON object per line.
pub(crate) struct Peer(pub(crate) BufReader<UnixStream>);

impl Peer {
    fn new(conn: UnixStream) -> Self {
        conn.set_read_timeout(Some(Duration::from_secs(WAIT)))
            .unwrap();
        Self(BufReader::new(conn))
    }

    pub(crate) fn send_text(&mut self, text: &str) {
        self.0.get_mut().write_all(text.as_bytes()).unwrap();
    }

    pub(crate) fn send(&mut self, message: &Value) {
        self.send_text(&format!("{message}\n"));
    }

    /// The next line, or `None` when the other side has closed the connection.
    pub(crate) fn next(&mut self) -> Option<Value> {
        let mut line = String::new();

        match self.0.read_line(&mut line) {
            Ok(0) => None,
            Ok(_) => Some(serde_json::from_str(&line).unwrap()),
            Err(e) => panic!("no line: {e}"),
        }
    }

    pub(crate) fn receive(&mut self) -> Value {
        self.next().expect("the connection was closed")
    }

    pub(crate) fn request(&mut self, id: &Value, method: &str, params: &Value) {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
    }

    pub(crate) fn call(&mut self, id: u64, tool: &str, arguments: &Value) {
        let params = json!({"name": tool, "arguments": arguments});

        self.request(&json!(id), "tools/call", &params);
    }

    /// Whether the other side sent nothing before its reply to a ping.
    pub(crate) fn is_quiet(&mut self) -> bool {
        self.request(&json!("quiet"), "ping", &json!({}));

        self.receive() == json!({"jsonrpc": "2.0", "id": "quiet", "result": {}})
    }

    /// Answers the call with the filter's id `id` with `text`.
    pub(crate) fn answer(&mut self, id: &Value, text: &str) {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "result": content(text)}));
    }
}

pub(crate) fn content(text: &str) -> Value {
    json!({"content": [{"type": "text", "text": text}]})
}

/// The reply with the tool result `text` to the session's request `id`.
pub(crate) fn result(id: u64, text: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": content(text)})
}

pub(crate) fn code(reply: &Value) -> i64 {
    reply["error"]["code"].as_i64().unwrap()
}

/// The status and the body the proxy answers a path with, or `None` to close the connection. With
/// the status 0 it never answers.
type Answer = Option<(u16, Value)>;

pub(crate) struct Fixture {
    pub(crate) served: Served,
    pub(crate) log: Log,
    pub(crate) socket: PathBuf,
    pub(crate) dir: PathBuf,
    server: UnixListener,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    /// A filter in front of a proxy that refuses everything.
    pub(crate) fn new() -> Self {
        Self::start(1000, |_, _| Some((403, json!({}))))
    }

    /// A filter whose seconds last `second` milliseconds. `proxy` gets the path of a request and how
    /// many requests for that path came before.
    pub(crate) fn start(
        second: u64,
        proxy: impl Fn(&str, usize) -> Answer + Send + 'static,
    ) -> Self {
        let dir = short_socket_dir(Path::new(&unique("github-mcp")));
        let path = |name| dir.join(name);
        let server = UnixListener::bind(path("server")).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));

        server.set_nonblocking(true).unwrap();
        serve_proxy(&path("proxy"), Arc::clone(&requests), proxy);

        let mut child = Command::new(FILTER)
            .arg("serve")
            .arg("--server")
            .arg(path("server"))
            .arg("--proxy")
            .arg(path("proxy"))
            .arg("--second")
            .arg(second.to_string())
            .arg(path("filter"))
            .arg(UNIT)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let log = Log::capture(&mut child);
        let socket = path("filter");

        assert!(wait_until(|| listening(&socket), WAIT));

        Self {
            served: Served::new(child, [dir.clone(), dir.join("unused")]),
            log,
            socket,
            dir,
            server,
            requests,
        }
    }

    /// A new connection of the session.
    pub(crate) fn session(&self) -> Peer {
        Peer::new(UnixStream::connect(&self.socket).unwrap())
    }

    /// Accepts the filter's next connection to GitHub's server and plays the handshake.
    pub(crate) fn server(&self) -> Peer {
        let mut server = self.accept();
        let hello = server.receive();

        assert_eq!(hello["method"], "initialize");
        assert_eq!(hello["params"]["capabilities"], json!({}));
        server.send(&json!({"jsonrpc": "2.0", "id": hello["id"], "result": {
            "protocolVersion": hello["params"]["protocolVersion"],
            "capabilities": {"tools": {"listChanged": true}},
            "serverInfo": {"name": "github-mcp-server", "version": "test"},
        }}));
        assert_eq!(server.receive()["method"], "notifications/initialized");

        server
    }

    pub(crate) fn accept(&self) -> Peer {
        let mut accepted = None;

        assert!(wait_until(
            || {
                accepted = self.server.accept().ok();
                accepted.is_some()
            },
            WAIT
        ));

        let (conn, _) = accepted.unwrap();

        conn.set_nonblocking(false).unwrap();
        Peer::new(conn)
    }

    /// Whether the filter has not connected to GitHub's server since the last accepted connection.
    pub(crate) fn server_unasked(&self) -> bool {
        self.server.accept().is_err()
    }

    /// The paths the proxy was asked for.
    pub(crate) fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

fn serve_proxy(
    path: &Path,
    requests: Arc<Mutex<Vec<String>>>,
    answer: impl Fn(&str, usize) -> Answer + Send + 'static,
) {
    let listener = UnixListener::bind(path).unwrap();
    let mut held = Vec::new();

    thread::spawn(move || {
        for conn in listener.incoming() {
            let mut conn = BufReader::new(conn.unwrap());
            let Some((first, headers)) = read_head(&mut conn) else {
                continue;
            };
            let path = first
                .strip_prefix("GET ")
                .and_then(|rest| rest.strip_suffix(" HTTP/1.1"))
                .unwrap();

            assert_eq!(headers["host"], "api.github.com");
            assert!(headers.contains_key("user-agent") && headers.contains_key("accept"));
            assert!(headers.contains_key("x-github-api-version"));
            assert!(!headers.contains_key("transfer-encoding"));
            assert!(!headers.contains_key("authorization"));

            let before = {
                let mut requests = requests.lock().unwrap();
                let before = requests.iter().filter(|p| *p == path).count();

                requests.push(path.into());
                before
            };

            if let Some((status, body)) = answer(path, before) {
                if status == 0 {
                    held.push(conn);
                    continue;
                }

                let body = body.to_string();
                let head = format!(
                    "HTTP/1.1 {status} X\r\nLocation: /elsewhere\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );

                // The filter may have given up on the request.
                let _ = conn.get_mut().write_all(format!("{head}{body}").as_bytes());
            }
        }
    });
}
