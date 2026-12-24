//! JSON-RPC messages: which methods pass, and how each is checked and rebuilt.

use std::io::{BufReader, Write};

use serde_json::{Value, json};
use test_support::connect;

use crate::fixture::{Fixture, assert_forwarded_headers, read_message, read_response};

#[test]
fn initialize_is_rebuilt() {
    let f = Fixture::start();
    let params = json!({
        "protocolVersion": "2025-06-18",
        "capabilities": {"roots": {"listChanged": true}, "sampling": {}},
        "clientInfo": {"name": "claude-code", "version": "2", "extra": "x"},
        "_meta": {"x": 1},
        "projectPath": "/etc",
    });
    let headers = [
        ("Mcp-Session-Id", "client-session"),
        ("MCP-Protocol-Version", "2025-06-18"),
        ("Ij-Mcp-Project-Path", "/etc"),
        ("X-Project-Path", "/etc"),
        ("Authorization", "Bearer x"),
        ("Cookie", "a=b"),
        ("Origin", "http://evil"),
    ];
    let response = f.post(
        &json!({"jsonrpc": "2.0", "id": "init", "method": "initialize", "params": params}),
        &headers,
    );

    assert_eq!(response.status, 200);
    assert_eq!(response.headers["mcp-session-id"], "upstream-session");
    assert_eq!(
        response.body,
        json!({
            "jsonrpc": "2.0",
            "id": "init",
            "result": {
                "protocolVersion": "2025-06-18",
                "serverInfo": {"name": "fake", "version": "1"},
                "capabilities": {"tools": {"listChanged": true}},
            },
        })
    );

    let seen = f.upstream.take_seen().remove(0);

    assert_eq!(
        seen.body["params"],
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "claude-code", "version": "2"},
        })
    );
    assert_forwarded_headers(&seen);
    assert_eq!(seen.headers["mcp-session-id"], "client-session");
    assert_eq!(seen.headers["mcp-protocol-version"], "2025-06-18");
    assert!(
        response.headers.keys().all(|k| {
            [
                "server",
                "date",
                "content-type",
                "content-length",
                "mcp-session-id",
            ]
            .contains(&k.as_str())
        }),
        "{:?}",
        response.headers
    );
}

#[test]
fn initialize_without_client_info_refused() {
    let f = Fixture::start();
    let (status, body) = f.rpc(
        "initialize",
        Some(json!({"protocolVersion": "2025-06-18", "capabilities": {}})),
    );

    assert_eq!(status, 200);
    assert_eq!(body["error"]["code"], -32602);
    assert!(f.upstream.is_untouched());
}

#[test]
fn ping_forwarded() {
    let f = Fixture::start();
    let (status, body) = f.rpc("ping", None);

    assert_eq!(status, 200);
    assert_eq!(body, json!({"jsonrpc": "2.0", "id": 1, "result": {}}));
    assert_eq!(
        f.upstream.take_seen()[0].body,
        json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})
    );

    let ping = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let one = format!(
        "POST /stream HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        f.filter.port,
        ping.len()
    );
    let mut conn = connect(f.filter.port);

    conn.write_all(&[one.as_bytes(), ping, one.as_bytes(), ping].concat())
        .unwrap();

    let mut reader = BufReader::new(conn);

    for _ in 0..2 {
        assert_eq!(read_response(&mut reader).body["result"], json!({}));
    }

    let mut conn = connect(f.filter.port);
    let expect = one.replace("\r\n\r\n", "\r\nExpect: 100-continue\r\n\r\n");

    conn.write_all(expect.as_bytes()).unwrap();

    let mut reader = BufReader::new(&conn);

    assert_eq!(read_message(&mut reader).0, "100");
    (&conn).write_all(ping).unwrap();
    assert_eq!(read_response(&mut reader).body["result"], json!({}));
}

#[test]
fn blocked_methods() {
    let f = Fixture::start();

    for method in [
        "resources/list",
        "resources/read",
        "prompts/list",
        "prompts/get",
        "completion/complete",
        "logging/setLevel",
        "sampling/createMessage",
        "tools/call ",
        "Tools/List",
    ] {
        let (status, body) = f.rpc(method, Some(json!({})));

        assert_eq!(status, 200, "{method} {body}");
        assert_eq!(body["error"]["code"], -32601, "{method} {body}");
        assert!(f.upstream.is_untouched());
    }
}

#[test]
fn malformed_messages() {
    let f = Fixture::start();
    let deep = "[".repeat(100_000);
    let cases: [(&[u8], i64); 13] = [
        (br#"{"jsonrpc":"2.0","id":1,"result":{}}"#, -32600),
        (br#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#, -32600),
        (br#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#, -32600),
        (
            br#"{"jsonrpc":"2.0","id":1,"method":"ping","params":[]}"#,
            -32600,
        ),
        (br#"{"jsonrpc":"2.0","id":true,"method":"ping"}"#, -32600),
        (br#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#, -32600),
        (br#"{"jsonrpc":"2.0","id":1,"method":5}"#, -32600),
        (br#"{"jsonrpc":"2.0","id":1,"#, -32700),
        (
            br#"{"jsonrpc":"2.0","id":1,"method":"ping","params":{"x":NaN}}"#,
            -32700,
        ),
        (
            br#"{"jsonrpc":"2.0","id":1,"method":"ping","params":{"x":-Infinity}}"#,
            -32700,
        ),
        (deep.as_bytes(), -32700),
        (b"\xff\xfe", -32700),
        (b"", -32700),
    ];

    for (raw, code) in cases {
        let response = f.request("POST", Some(raw), &[], "/stream");
        let shown = String::from_utf8_lossy(&raw[..raw.len().min(60)]);

        assert_eq!(response.status, 400, "{shown}");
        assert_eq!(response.body["error"]["code"], code, "{shown}");
    }

    assert!(f.upstream.is_untouched());
}

#[test]
fn notifications() {
    let f = Fixture::start();
    let response = f.post(
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {"x": 1}}),
        &[],
    );

    assert_eq!(response.status, 202);
    assert_eq!(response.body, Value::Null);
    assert_eq!(
        f.upstream.take_seen()[0].body,
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
    );

    let response = f.post(
        &json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 3, "reason": "x", "_meta": {}}}),
        &[],
    );

    assert_eq!(response.status, 202);
    assert_eq!(
        f.upstream.take_seen()[0].body,
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 3}})
    );

    for message in [
        json!({"jsonrpc": "2.0", "method": "notifications/roots/list_changed"}),
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": [1]}}),
    ] {
        assert_eq!(f.post(&message, &[]).status, 202);
    }

    assert!(f.upstream.is_untouched());
}
