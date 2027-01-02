use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{env, fs, thread};

use serde_json::{Value, json};
use test_support::{
    Log, Served, Tmux, WAIT, Zenity, listening, read_head, short_socket_dir, unique, wait_until,
};

pub(crate) const FILTER: &str = env!("CARGO_BIN_EXE_github-mcp-filter");
pub(crate) const UNIT: &str = "claude-jail-test";
const CLIENT: &str = env!("CARGO_BIN_EXE_claude-github");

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

/// The result's text of the reply, or the message of its error without the filter's name.
pub(crate) fn said(reply: &Value) -> &str {
    reply["result"]["content"][0]["text"]
        .as_str()
        .or_else(|| {
            reply["error"]["message"]
                .as_str()?
                .strip_prefix("github-mcp-filter: ")
        })
        .unwrap_or_else(|| panic!("{reply}"))
}

/// The status and the body the proxy answers with, or `None` to close the connection. The status 0
/// leaves it open without an answer, a body of null is an empty one, and a string is sent as it is.
pub(crate) type Answer = Option<(u16, Value)>;

pub(crate) struct Fixture {
    pub(crate) served: Served,
    pub(crate) log: Log,
    pub(crate) socket: PathBuf,
    pub(crate) dir: PathBuf,
    server: UnixListener,
    requests: Requests,
    pub(crate) zenity: Zenity,
    pub(crate) tmux: Tmux,
}

/// What the proxy was asked for: a path, with the method before it unless that is GET, and the body.
type Requests = Arc<Mutex<Vec<(String, String)>>>;

impl Fixture {
    /// A filter in front of a proxy that refuses everything.
    pub(crate) fn new() -> Self {
        Self::start(1000, |_, _| Some((403, json!({}))))
    }

    /// A filter whose seconds last `second` milliseconds. `proxy` gets the path of a request and how
    /// many requests for that path came before.
    pub(crate) fn start(
        second: u64,
        proxy: impl Fn(&str, usize) -> Answer + Send + Sync + 'static,
    ) -> Self {
        Self::spawn(second, proxy, |_, _| {})
    }

    /// The same, with `setup` of the command, which gets the directory of the fake `tmux` too.
    pub(crate) fn spawn(
        second: u64,
        proxy: impl Fn(&str, usize) -> Answer + Send + Sync + 'static,
        setup: impl FnOnce(&Path, &mut Command),
    ) -> Self {
        // Not below /tmp, which may be mounted noexec.
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(unique("github-mcp"));

        fs::create_dir_all(&base).unwrap();

        let zenity = Zenity::install(&base);
        let tmux = Tmux::install(&base);
        let dir = short_socket_dir(&base);
        let path = |name| dir.join(name);
        let server = UnixListener::bind(path("server")).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));

        server.set_nonblocking(true).unwrap();
        serve_proxy(&path("proxy"), Arc::clone(&requests), proxy);

        let mut command = Command::new(FILTER);

        command
            .arg("serve")
            .arg("--server")
            .arg(path("server"))
            .arg("--proxy")
            .arg(path("proxy"))
            .arg("--zenity")
            .arg(zenity.path())
            .args(["--prompt-timeout", "540", "--second"])
            .arg(second.to_string())
            .env("DISPLAY", ":test")
            .env("XDG_RUNTIME_DIR", &dir)
            .stdout(Stdio::piped());
        setup(&base, &mut command);

        let mut child = command.arg(path("filter")).arg(UNIT).spawn().unwrap();
        let log = Log::capture(&mut child);
        let socket = path("filter");

        assert!(wait_until(|| listening(&socket), WAIT));

        Self {
            served: Served::new(child, [dir.clone(), base]),
            log,
            socket,
            dir,
            server,
            requests,
            zenity,
            tmux,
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

    /// What the proxy was asked for, without the bodies.
    pub(crate) fn requests(&self) -> Vec<String> {
        let requests = self.requests.lock().unwrap();

        requests.iter().map(|(target, _)| target.clone()).collect()
    }

    /// The writes the proxy got, with their bodies.
    pub(crate) fn writes(&self) -> Vec<(String, String)> {
        let mut requests = self.requests.lock().unwrap().clone();

        requests.retain(|(target, _)| !target.starts_with('/'));
        requests
    }

    /// Whether a line that begins with `start` was logged within [`WAIT`] seconds.
    pub(crate) fn logged_start(&self, start: &str) -> bool {
        wait_until(
            || self.log.lines().iter().any(|l| l.starts_with(start)),
            WAIT,
        )
    }

    /// Calls `tool` on a connection of its own and returns what it said.
    pub(crate) fn ask(&self, tool: &str, arguments: &Value) -> String {
        let mut session = self.session();

        session.call(1, tool, arguments);

        said(&session.receive()).into()
    }

    /// Calls `tool` like [`Self::ask`] and replies `reply` to the prompt in the fake tmux.
    pub(crate) fn ask_in_terminal(&self, tool: &str, arguments: &Value, reply: &str) -> String {
        let mut session = self.session();

        session.call(1, tool, arguments);
        self.tmux.answer(reply);

        said(&session.receive()).into()
    }

    /// Runs the client with `words`.
    pub(crate) fn client(&self, words: &[&str]) -> Output {
        Command::new(CLIENT)
            .args(words)
            .env("CLAUDE_GITHUB_MCP_SOCK", &self.socket)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

fn serve_proxy(
    path: &Path,
    requests: Requests,
    answer: impl Fn(&str, usize) -> Answer + Send + Sync + 'static,
) {
    let listener = UnixListener::bind(path).unwrap();
    let answer = Arc::new(answer);

    thread::spawn(move || {
        for conn in listener.incoming() {
            let (requests, answer) = (Arc::clone(&requests), Arc::clone(&answer));

            thread::spawn(move || serve_request(conn.unwrap(), &requests, &*answer));
        }
    });
}

fn serve_request(conn: UnixStream, requests: &Requests, answer: &dyn Fn(&str, usize) -> Answer) {
    let mut conn = BufReader::new(conn);
    let Some((first, headers)) = read_head(&mut conn) else {
        return;
    };
    let target = first.strip_suffix(" HTTP/1.1").unwrap();
    let target = target.strip_prefix("GET ").unwrap_or(target);

    assert_eq!(headers["host"], "api.github.com");
    assert!(headers.contains_key("user-agent") && headers.contains_key("accept"));
    assert_eq!(headers["x-github-api-version"], "2022-11-28");
    assert!(!headers.contains_key("transfer-encoding"));
    assert!(!headers.contains_key("authorization"));
    assert_eq!(
        headers.contains_key("content-length"),
        !target.starts_with('/')
    );

    let length = headers
        .get("content-length")
        .map_or(0, |l| l.parse().unwrap());
    let mut body = vec![0; length];

    conn.read_exact(&mut body).unwrap();

    let before = {
        let mut requests = requests.lock().unwrap();
        let before = requests.iter().filter(|(t, _)| *t == target).count();

        requests.push((target.into(), String::from_utf8(body).unwrap()));
        before
    };

    match answer(target, before) {
        None => {}
        Some((0, _)) => {
            // Until the filter gives up.
            let _ = conn.read(&mut [0; 1]);
        }
        Some((status, body)) => {
            let body = match body {
                Value::Null => String::new(),
                Value::String(raw) => raw,
                body => body.to_string(),
            };
            let head = format!(
                "HTTP/1.1 {status} X\r\nLocation: /elsewhere\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );

            // The filter may have given up on the request.
            let _ = conn.get_mut().write_all(format!("{head}{body}").as_bytes());
        }
    }
}
