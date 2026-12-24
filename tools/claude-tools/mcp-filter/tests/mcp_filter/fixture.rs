use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::{fs, mem, thread};

use serde_json::{Value, json};
use test_support::{Client, connect, read_head, unique, wait_until};

pub(crate) const MCP_FILTER: &str = env!("CARGO_BIN_EXE_mcp-filter");
const MAX_RESPONSE: usize = 16 << 20;
const FIXTURE_TOOLS: &str = r#"[
{"name":"search_symbol","inputSchema":{"properties":{"q":{"type":"string"},"paths":{"type":"array","items":{"type":"string"}},"include_external":{"type":"boolean"},"limit":{"type":"integer"},"projectPath":{"type":"string"}},"required":["q"],"type":"object"}},
{"name":"get_symbol_info","inputSchema":{"properties":{"filePath":{"type":"string"},"line":{"type":"integer"},"column":{"type":"integer"},"projectPath":{"type":"string"}},"required":["filePath","line","column"],"type":"object"}},
{"name":"analyze_calls","inputSchema":{"properties":{"symbolFqn":{"type":"string"},"analysisKind":{"type":"string","enum":["INCOMING_CALLS","OUTGOING_CALLS"]},"depth":{"type":"integer"},"maxChildren":{"type":"integer"},"maxNodes":{"type":"integer"},"treePath":{"type":"array","items":{"type":"string"}},"childOffset":{"type":"integer"},"timeout":{"type":"integer"},"projectPath":{"type":"string"}},"required":["symbolFqn","analysisKind"],"type":"object"}},
{"name":"get_project_modules","inputSchema":{"properties":{"projectPath":{"type":"string"}},"required":[],"type":"object"}},
{"name":"get_project_dependencies","inputSchema":{"properties":{"projectPath":{"type":"string"}},"required":[],"type":"object"}},
{"name":"get_all_open_file_paths","inputSchema":{"properties":{"projectPath":{"type":"string"}},"required":[],"type":"object"}},
{"name":"get_composer_dependencies","inputSchema":{"properties":{"nameFilter":{"type":"string"},"projectPath":{"type":"string"}},"required":[],"type":"object"}},
{"name":"get_structural_patterns","inputSchema":{"properties":{"category":{"type":"string"},"projectPath":{"type":"string"}},"required":[],"type":"object"}},
{"name":"search_structural","inputSchema":{"properties":{"pattern":{"type":"string"},"fileType":{"type":"string"},"directoryToSearch":{"type":"string"},"constraints":{"type":"object","additionalProperties":{"type":"object","required":[],"properties":{"regex":{"type":["string","null"]},"invertRegex":{"type":["boolean","null"]},"minCount":{"type":["integer","null"]},"maxCount":{"type":["integer","null"]},"exprType":{"type":["string","null"]},"invertExprType":{"type":["boolean","null"]},"wholeWordsOnly":{"type":["boolean","null"]},"withinHierarchy":{"type":["boolean","null"]}}}},"maxResults":{"type":"integer"},"timeout":{"type":"integer"},"projectPath":{"type":"string"}},"required":["pattern","fileType"],"type":"object"}},
{"name":"execute_tool","inputSchema":{"properties":{"command":{"type":"string"},"projectPath":{"type":"string"}},"required":["command"],"type":"object"}},
{"name":"execute_terminal_command","inputSchema":{"properties":{"command":{"type":"string"},"executeInShell":{"type":"boolean"},"reuseExistingTerminalWindow":{"type":"boolean"},"timeout":{"type":"integer"},"maxLinesCount":{"type":"integer"},"truncateMode":{"type":"string","enum":["START","MIDDLE","END","NONE"]},"projectPath":{"type":"string"}},"required":["command"],"type":"object"}},
{"name":"read_file","inputSchema":{"properties":{"file_path":{"type":"string"},"offset":{"type":"integer"},"limit":{"type":"integer"},"projectPath":{"type":"string"}},"required":["file_path"],"type":"object"}},
{"name":"apply_patch","inputSchema":{"properties":{"input":{"type":"string"},"patch":{"type":"string"},"projectPath":{"type":"string"}},"required":[],"type":"object"}}
]"#;
const FORWARDED_HEADERS: [&str; 7] = [
    "host",
    "accept",
    "accept-encoding",
    "content-type",
    "content-length",
    "mcp-session-id",
    "mcp-protocol-version",
];

#[derive(Clone, Copy)]
pub(crate) enum Mode {
    Json,
    Sse,
    SseChunked,
    SseNomatch,
    Garbage,
    Html,
    Oversize,
    WrongId,
    RpcError,
    Expired,
    ExpiredText,
}

pub(crate) struct Seen {
    pub(crate) verb: String,
    pub(crate) headers: BTreeMap<String, String>,
    pub(crate) body: Value,
}

pub(crate) struct Upstream {
    port: u16,
    mode: Mutex<Mode>,
    seen: Mutex<Vec<Seen>>,
}

impl Upstream {
    fn serve() -> Arc<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let upstream = Arc::new(Self {
            port: listener.local_addr().unwrap().port(),
            mode: Mutex::new(Mode::Json),
            seen: Mutex::new(Vec::new()),
        });
        let server = Arc::clone(&upstream);

        thread::spawn(move || {
            for conn in listener.incoming() {
                server.answer(conn.unwrap());
            }
        });

        upstream
    }

    pub(crate) fn set_mode(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
    }

    pub(crate) fn take_seen(&self) -> Vec<Seen> {
        mem::take(&mut *self.seen.lock().unwrap())
    }

    pub(crate) fn is_untouched(&self) -> bool {
        self.seen.lock().unwrap().is_empty()
    }

    fn answer(&self, conn: TcpStream) {
        let mut reader = BufReader::new(&conn);
        let (verb, headers) = read_message(&mut reader);
        let length = headers
            .get("content-length")
            .map_or(0, |l| l.parse().unwrap());
        let mut data = vec![0; length];

        reader.read_exact(&mut data).unwrap();

        let body = if data.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&data).unwrap()
        };

        self.seen.lock().unwrap().push(Seen {
            verb: verb.clone(),
            headers,
            body: body.clone(),
        });

        if verb == "DELETE" {
            return reply(&conn, 200, b"", "text/plain");
        }

        let Some(id) = body.get("id") else {
            return reply(&conn, 202, b"", "application/json");
        };
        let result = match body["method"].as_str().unwrap() {
            "initialize" => json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {"listChanged": true}, "resources": {}, "prompts": {}, "logging": {}},
                "serverInfo": {"name": "fake", "version": "1"},
                "instructions": "call execute_terminal_command",
            }),
            "tools/list" => json!({"tools": fixture_tools(), "nextCursor": "page-2"}),
            "tools/call" => json!({"content": [{"type": "text", "text": "ok"}], "isError": false}),
            _ => json!({}),
        };
        let answer = json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string();
        let other = json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progress": 1}});
        let wrong = json!({"jsonrpc": "2.0", "id": "other", "result": {"tools": []}});
        let stream =
            format!("event: message\ndata: {other}\n\ndata: {wrong}\n\nid: 7\ndata: {answer}\n\n");
        let mode = *self.mode.lock().unwrap();

        match mode {
            Mode::Json => reply(&conn, 200, answer.as_bytes(), "application/json"),
            Mode::Sse => reply(&conn, 200, stream.as_bytes(), "text/event-stream"),
            Mode::SseChunked => reply_chunked(&conn, stream.as_bytes()),
            Mode::SseNomatch => reply(
                &conn,
                200,
                format!("data: {other}\n\n").as_bytes(),
                "text/event-stream",
            ),
            Mode::Garbage => reply(&conn, 200, b"{not json", "application/json"),
            Mode::Html => reply(&conn, 200, b"<html></html>", "text/html"),
            Mode::Oversize => {
                let big =
                    json!({"jsonrpc": "2.0", "id": id, "result": {"x": "a".repeat(MAX_RESPONSE)}});

                reply(&conn, 200, big.to_string().as_bytes(), "application/json");
            }
            Mode::WrongId => reply(
                &conn,
                200,
                br#"{"jsonrpc":"2.0","id":"other","result":{}}"#,
                "application/json",
            ),
            Mode::RpcError => {
                let error = json!({"code": -32000, "message": "boom", "data": {"secret": 1}});
                let data = json!({"jsonrpc": "2.0", "id": id, "error": error}).to_string();

                reply(&conn, 200, data.as_bytes(), "application/json");
            }
            Mode::Expired => reply(
                &conn,
                404,
                br#"{"error":"session not found"}"#,
                "application/json",
            ),
            Mode::ExpiredText => reply(&conn, 404, b"session not found", "text/plain"),
        }
    }
}

fn reply(mut conn: &TcpStream, status: u16, data: &[u8], content_type: &str) {
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nMcp-Session-Id: upstream-session\r\n\r\n",
        data.len()
    );

    // The filter hangs up early on an oversized answer.
    let _ = conn.write_all(&[head.as_bytes(), data].concat());
}

fn reply_chunked(mut conn: &TcpStream, data: &[u8]) {
    let mut out = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nMcp-Session-Id: upstream-session\r\n\r\n".to_vec();

    for chunk in data.chunks(50) {
        out.extend(format!("{:x};ext=1\r\n", chunk.len()).as_bytes());
        out.extend(chunk);
        out.extend(b"\r\n");
    }

    out.extend(b"0\r\n\r\n");
    conn.write_all(&out).unwrap();
}

/// The status of a reply or the method of a request, and its headers.
pub(crate) fn read_message(reader: &mut impl BufRead) -> (String, BTreeMap<String, String>) {
    let (first, headers) = read_head(reader).expect("no complete HTTP head");
    let mut words = first.split(' ');
    let start = match words.next() {
        Some(version) if version.starts_with("HTTP/") => words.next(),
        method => method,
    };

    (start.unwrap().to_string(), headers)
}

pub(crate) struct Response {
    pub(crate) status: u16,
    pub(crate) headers: BTreeMap<String, String>,
    pub(crate) body: Value,
}

pub(crate) fn read_response(reader: &mut impl BufRead) -> Response {
    let (status, headers) = read_message(reader);
    let length = headers
        .get("content-length")
        .map_or(0, |l| l.parse().unwrap());
    let mut data = vec![0; length];

    reader.read_exact(&mut data).unwrap();

    Response {
        status: status.parse().unwrap(),
        headers,
        body: if data.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&data).unwrap()
        },
    }
}

pub(crate) struct Filter {
    pub(crate) port: u16,
    child: Child,
}

impl Filter {
    // The filter binds port 0 itself: a port picked here and handed over could be
    // taken by another test's connection before the filter binds it.
    pub(crate) fn spawn(upstream: u16, root: &str) -> Self {
        let child = Command::new(MCP_FILTER)
            .args(["0", &upstream.to_string(), root])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut port = None;

        assert!(
            wait_until(
                || {
                    port = listening_port(child.id());
                    port.is_some()
                },
                5
            ),
            "the filter did not start"
        );

        Self {
            port: port.unwrap(),
            child,
        }
    }
}

impl Drop for Filter {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) struct Fixture {
    pub(crate) base: String,
    pub(crate) root: String,
    pub(crate) proj: String,
    pub(crate) upstream: Arc<Upstream>,
    pub(crate) filter: Filter,
}

impl Fixture {
    pub(crate) fn start() -> Self {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(unique("mcp-filter"));

        fs::create_dir_all(&base).unwrap();

        let base = fs::canonicalize(base).unwrap().display().to_string();

        make_tree(&base);

        let root = format!("{base}/code");
        let upstream = Upstream::serve();
        let filter = Filter::spawn(upstream.port, &root);

        Self {
            proj: format!("{root}/proj"),
            base,
            root,
            upstream,
            filter,
        }
    }

    pub(crate) fn request(
        &self,
        verb: &str,
        body: Option<&[u8]>,
        headers: &[(&str, &str)],
        path: &str,
    ) -> Response {
        request_to(self.filter.port, verb, body, headers, path)
    }

    pub(crate) fn post(&self, message: &Value, headers: &[(&str, &str)]) -> Response {
        self.request(
            "POST",
            Some(message.to_string().as_bytes()),
            headers,
            "/stream",
        )
    }

    pub(crate) fn rpc(&self, method: &str, params: Option<Value>) -> (u16, Value) {
        rpc_to(self.filter.port, method, params)
    }

    fn call(&self, name: Value, arguments: Value) -> (u16, Value) {
        self.rpc(
            "tools/call",
            Some(json!({"name": name, "arguments": arguments})),
        )
    }

    pub(crate) fn assert_refused(&self, name: impl Into<Value>, arguments: Value) {
        let (status, body) = self.call(name.into(), arguments.clone());

        assert_eq!(status, 200, "{arguments} {body}");
        assert_eq!(body["error"]["code"], -32602, "{arguments} {body}");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .starts_with("claude-mcp-filter: "),
            "{body}"
        );
        assert!(self.upstream.is_untouched());
    }

    pub(crate) fn forwarded_arguments(&self, name: &str, arguments: Value) -> Value {
        self.upstream.take_seen();

        let (status, body) = self.call(json!(name), arguments.clone());

        assert_eq!(status, 200, "{arguments} {body}");
        assert_eq!(
            body["result"]["content"][0]["text"], "ok",
            "{arguments} {body}"
        );

        self.upstream.take_seen().remove(0).body["params"]["arguments"].take()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::set_permissions(
            format!("{}/locked", self.proj),
            fs::Permissions::from_mode(0o700),
        );
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn request_to(
    port: u16,
    verb: &str,
    body: Option<&[u8]>,
    headers: &[(&str, &str)],
    path: &str,
) -> Response {
    let client = Client {
        port,
        headers: vec![
            ("Host", format!("127.0.0.1:{port}")),
            ("Accept-Encoding", "identity".to_string()),
            ("Content-Type", "application/json".to_string()),
            ("Accept", "application/json, text/event-stream".to_string()),
        ],
        content_type: None,
    };
    let mut conn = connect(port);

    conn.write_all(&client.request_bytes(verb, path, headers, body))
        .unwrap();

    read_response(&mut BufReader::new(conn))
}

pub(crate) fn rpc_to(port: u16, method: &str, params: Option<Value>) -> (u16, Value) {
    let mut message = json!({"jsonrpc": "2.0", "id": 1, "method": method});

    if let Some(params) = params {
        message["params"] = params;
    }

    let response = request_to(
        port,
        "POST",
        Some(message.to_string().as_bytes()),
        &[],
        "/stream",
    );

    (response.status, response.body)
}

pub(crate) fn assert_forwarded_headers(seen: &Seen) {
    let unexpected: Vec<&String> = seen
        .headers
        .keys()
        .filter(|k| !FORWARDED_HEADERS.contains(&k.as_str()))
        .collect();

    assert!(unexpected.is_empty(), "{unexpected:?}");
}

pub(crate) fn fixture_tools() -> Value {
    serde_json::from_str(FIXTURE_TOOLS).unwrap()
}

fn listening_port(pid: u32) -> Option<u16> {
    let sockets: Vec<String> = fs::read_dir(format!("/proc/{pid}/fd"))
        .ok()?
        .filter_map(|entry| fs::read_link(entry.ok()?.path()).ok())
        .filter_map(|link| {
            let inode = link.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?;

            Some(inode.to_string())
        })
        .collect();
    let table = fs::read_to_string("/proc/net/tcp").ok()?;

    table.lines().skip(1).find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let listening = fields[3] == "0A" && sockets.iter().any(|inode| inode == fields[9]);
        let port = fields[1].split(':').nth(1)?;

        listening.then(|| u16::from_str_radix(port, 16).ok())?
    })
}

fn make_tree(base: &str) {
    let root = format!("{base}/code");
    let project = format!("{root}/proj");

    for directory in [
        format!("{project}/src"),
        format!("{root}/other"),
        format!("{base}/outside"),
    ] {
        fs::create_dir_all(directory).unwrap();
    }

    for path in [
        format!("{project}/src/main.rs"),
        format!("{project}/README"),
        format!("{base}/outside/secret"),
    ] {
        fs::write(path, "x\n").unwrap();
    }

    for (link, target) in [
        (format!("{project}/inner"), "src".to_string()),
        (format!("{project}/inner_file"), "src/main.rs".to_string()),
        (format!("{project}/leak"), format!("{base}/outside/secret")),
        (format!("{project}/leakdir"), format!("{base}/outside")),
        (format!("{project}/up"), format!("{root}/other")),
        (format!("{root}/projlink"), "proj".to_string()),
        (format!("{root}/sub"), format!("{base}/outside")),
        (format!("{base}/rootlink"), "code".to_string()),
    ] {
        symlink(target, link).unwrap();
    }
}
