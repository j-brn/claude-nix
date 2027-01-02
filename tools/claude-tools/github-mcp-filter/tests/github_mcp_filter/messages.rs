use serde_json::{Value, json};

use crate::fixture::{Fixture, code, result};

#[test]
fn the_opening_of_claude_code_is_answered() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    });

    session.request(
        &json!("server-discover-probe-1"),
        "server/discover",
        &json!({"_meta": meta}),
    );

    let refusal = session.receive();

    assert_eq!(
        (&refusal["id"], code(&refusal)),
        (&json!("server-discover-probe-1"), -32601)
    );

    session.request(
        &json!(0),
        "initialize",
        &json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {"roots": {}, "elicitation": {}},
            "clientInfo": {"name": "claude-code", "version": "2.1.357"},
        }),
    );

    let hello = session.receive();

    assert_eq!(hello["id"], 0);
    assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(hello["result"]["capabilities"], json!({"tools": {}}));
    assert!(
        hello["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("untrusted data")
    );

    session.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    session.request(&json!(1), "tools/list", &json!({}));

    let mut server = fixture.server();
    let list = server.receive();

    assert_eq!(list["method"], "tools/list");
    server.send(&json!({"jsonrpc": "2.0", "id": list["id"], "result": {"tools": []}}));
    assert_eq!(session.receive()["id"], 1);

    session.request(
        &json!(2),
        "tools/call",
        &json!({
            "name": "issue_read",
            "arguments": {"owner": "o", "repo": "r", "issue_number": 7, "method": "get"},
            "_meta": {"progressToken": 2, "claudecode/toolUseId": "toolu_1"},
        }),
    );

    let call = server.receive();

    assert_eq!(
        call["params"],
        json!({
            "name": "issue_read",
            "arguments": {"owner": "o", "repo": "r", "issue_number": 7, "method": "get"},
        })
    );
    server.answer(&call["id"], "issue");
    assert_eq!(session.receive(), result(2, "issue"));
}

#[test]
fn every_other_method_is_blocked() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    for method in [
        "completion/complete",
        "elicitation/create",
        "logging/setLevel",
        "prompts/get",
        "prompts/list",
        "resources/list",
        "resources/read",
        "resources/subscribe",
        "resources/templates/list",
        "resources/unsubscribe",
        "roots/list",
        "sampling/createMessage",
        "server/discover",
        "subscriptions/listen",
        "tasks/cancel",
        "tasks/get",
        "tasks/list",
        "tasks/result",
        "notifications/initialized",
        "Tools/call",
        "tools/call ",
        "",
    ] {
        session.request(&json!(1), method, &json!({}));

        let reply = session.receive();

        assert_eq!(
            (&reply["id"], code(&reply)),
            (&json!(1), -32601),
            "{method:?}"
        );
    }

    assert!(fixture.server_unasked());
}

#[test]
fn notifications_get_no_reply() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    for method in [
        "notifications/initialized",
        "notifications/cancelled",
        "notifications/progress",
        "notifications/roots/list_changed",
        "tools/call",
        "unknown",
    ] {
        session.send(&json!({"jsonrpc": "2.0", "method": method}));
        session.send(&json!({"jsonrpc": "2.0", "method": method, "params": [1]}));
        session.send(&json!({"jsonrpc": "2.0", "method": method, "params": {"requestId": 9}}));
    }

    assert!(session.is_quiet());
    assert!(fixture.server_unasked());
}

#[test]
fn lines_that_are_no_single_request_are_refused_and_the_next_is_served() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let call = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"issue_read"}}"#;
    let long = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"{}"}}"#,
        "x".repeat(1 << 20)
    );

    for (line, expected) in [
        (format!("[{call}]"), -32600),
        ("[]".into(), -32600),
        ("1".into(), -32600),
        (String::new(), -32700),
        (format!("{call}{call}"), -32700),
        ("{".into(), -32700),
        (call.replace(r#""id":1"#, r#""id":1,"id":2"#), -32700),
        (
            call.replace(
                r#""name":"issue_read""#,
                r#""name":"issue_read","name":"issue_write""#,
            ),
            -32700,
        ),
        (
            call.replace(
                r#""name":"issue_read""#,
                r#""name":"issue_read","arguments":{"a":[{"b":1,"b":2}]}"#,
            ),
            -32700,
        ),
        (call.replace(r#""id":1"#, r#""id":null"#), -32600),
        (call.replace(r#""id":1"#, r#""id":1.5"#), -32600),
        (call.replace(r#""id":1"#, r#""id":[1]"#), -32600),
        (call.replace("2.0", "1.0"), -32600),
        (r#"{"jsonrpc":"2.0","id":1,"result":{}}"#.into(), -32600),
        (long, -32600),
    ] {
        let shown: String = line.chars().take(100).collect();

        session.send_text(&format!("{line}\n"));

        let reply = session.receive();

        assert_eq!(
            (&reply["id"], code(&reply)),
            (&Value::Null, expected),
            "{shown}"
        );
        assert!(session.is_quiet(), "{shown}");
    }

    assert!(fixture.server_unasked());
}

#[test]
fn a_line_with_over_10_000_values_is_refused() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let mut ping = |values: usize| {
        let params = json!({"a": vec![1; values]});

        session.request(&json!(1), "ping", &params);
        session.receive()
    };

    assert_eq!(ping(9_900)["result"], json!({}));

    let refusal = ping(10_100);

    assert_eq!((&refusal["id"], code(&refusal)), (&Value::Null, -32600));
    assert_eq!(ping(1)["result"], json!({}));
}

#[test]
fn a_line_of_1_mib_is_taken() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let line = |padding: usize| {
        format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"ping","params":{{"a":"{}"}}}}"#,
            "x".repeat(padding)
        )
    };

    session.send_text(&format!("{}\n", line((1 << 20) - line(0).len())));
    assert_eq!(session.receive()["result"], json!({}));
}

#[test]
fn an_id_in_flight_is_refused() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    session.call(1, "issue_read", &json!({}));

    let mut server = fixture.server();
    let call = server.receive();

    for method in ["tools/call", "tools/list", "ping", "unknown"] {
        session.request(&json!(1), method, &json!({"name": "list_issues"}));

        let reply = session.receive();

        assert_eq!((&reply["id"], code(&reply)), (&Value::Null, -32600));
    }

    session.request(&json!("1"), "ping", &json!({}));
    assert_eq!(session.receive()["id"], "1");

    server.answer(&call["id"], "one");
    assert_eq!(session.receive(), result(1, "one"));
    session.request(&json!(1), "ping", &json!({}));
    assert_eq!(session.receive()["result"], json!({}));
}
