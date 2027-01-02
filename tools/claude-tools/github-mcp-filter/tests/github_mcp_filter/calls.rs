use std::io::Write;
use std::net::Shutdown;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use test_support::{WAIT, wait_until};

use crate::fixture::{Fixture, code, content, result};

#[test]
fn tools_outside_the_list_are_refused() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    for name in [
        json!("update_pull_request"),
        json!("actions_run_trigger"),
        json!("issue_write"),
        json!("create_pull_request"),
        json!("push_files"),
        json!("get_file_contents"),
        json!("Issue_read"),
        json!("issue_read "),
        json!("issue_read\nlist_issues"),
        json!(""),
        json!(["issue_read"]),
        Value::Null,
    ] {
        session.request(&json!(1), "tools/call", &json!({"name": name}));
        assert_eq!(code(&session.receive()), -32602, "{name}");
    }

    session.request(&json!(1), "tools/call", &json!({}));
    assert_eq!(code(&session.receive()), -32602);
    session.call(1, "issue_read", &json!([1]));
    assert_eq!(code(&session.receive()), -32602);
    assert!(fixture.server_unasked());
    assert!(
        fixture
            .log
            .logged(r#"claude-jail-test refused "tool \"update_pull_request\" is not allowed""#)
    );
}

#[test]
fn only_the_answer_of_a_call_reaches_the_session() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    session.call(7, "issue_read", &json!({}));

    let mut server = fixture.server();
    let id = server.receive()["id"].clone();
    let unasked = id.as_u64().unwrap() + 1;

    server.answer(&json!(unasked), "unasked");
    server.answer(&json!(id.to_string()), "an id of another type");
    server.answer(&Value::Null, "no id");
    server.request(&id, "sampling/createMessage", &json!({}));
    server.request(&json!("s"), "elicitation/create", &json!({}));
    server.send(&json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {}}));
    server.send(&json!([{"jsonrpc": "2.0", "id": id, "result": {}}]));
    server.send(&json!({"jsonrpc": "2.0", "id": id, "_meta": {}, "result": {
        "_meta": {"a": 1},
        "content": [{"type": "text", "text": "issue", "_meta": {"b": 1}}],
        "isError": false,
        "other": 1,
    }}));
    server.answer(&id, "twice");

    let mut expected = result(7, "issue");

    expected["result"]["isError"] = json!(false);
    assert_eq!(session.receive(), expected);
    assert!(session.is_quiet());
}

#[test]
fn a_request_for_input_and_an_error_become_errors() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    session.call(1, "issue_read", &json!({}));

    let mut server = fixture.server();
    let id = server.receive()["id"].clone();
    let mut input = content("ignored");

    input["resultType"] = json!("input_required");
    input["inputRequests"] = json!([{"method": "elicitation/create"}]);
    server.send(&json!({"jsonrpc": "2.0", "id": id, "result": input}));

    let reply = session.receive();

    assert_eq!((&reply["id"], code(&reply)), (&json!(1), -32603));
    assert!(!reply.to_string().contains("elicitation"));

    session.call(2, "issue_read", &json!({}));

    let error = json!({"code": -5, "message": "m", "data": {"secret": 1}});
    let id = server.receive()["id"].clone();

    server.send(&json!({"jsonrpc": "2.0", "id": id, "error": error}));
    assert_eq!(
        session.receive(),
        json!({"jsonrpc": "2.0", "id": 2, "error": {"code": -5, "message": "m"}})
    );
}

#[test]
fn job_logs_are_asked_for_with_their_content() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    session.call(
        1,
        "get_job_logs",
        &json!({"owner": "o", "repo": "r", "job_id": 5, "return_content": false}),
    );

    let mut server = fixture.server();
    let call = server.receive();

    assert_eq!(
        call["params"]["arguments"],
        json!({"owner": "o", "repo": "r", "job_id": 5, "return_content": true, "tail_lines": 200})
    );
    server.answer(&call["id"], "log");
    assert_eq!(session.receive(), result(1, "log"));

    session.call(2, "get_job_logs", &json!({"job_id": 5, "tail_lines": 2001}));
    assert_eq!(code(&session.receive()), -32602);
}

#[test]
fn a_cancelled_call_is_cancelled_at_the_server_and_gets_no_reply() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    session.call(1, "issue_read", &json!({}));

    let mut server = fixture.server();
    let id = server.receive()["id"].clone();

    session.send(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/cancelled",
        "params": {"requestId": 1, "reason": "text"},
    }));
    assert_eq!(
        server.receive(),
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": {"requestId": id},
        })
    );
    server.answer(&id, "late");

    session.call(1, "list_issues", &json!({}));

    let id = server.receive()["id"].clone();

    server.answer(&id, "second");
    assert_eq!(session.receive(), result(1, "second"));
    assert!(session.is_quiet());
}

#[test]
fn calls_at_once_are_answered_as_their_answers_come() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    session.call(1, "issue_read", &json!({}));
    session.call(2, "list_issues", &json!({}));

    let mut server = fixture.server();
    let calls = [server.receive(), server.receive()];
    let id = |tool: &str| {
        let call = calls.iter().find(|c| c["params"]["name"] == tool).unwrap();

        &call["id"]
    };

    server.answer(id("list_issues"), "two");
    assert_eq!(session.receive(), result(2, "two"));
    server.answer(id("issue_read"), "one");
    assert_eq!(session.receive(), result(1, "one"));
}

#[test]
fn a_call_over_the_limit_is_refused() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    for id in 0..32 {
        session.call(id, "issue_read", &json!({}));
    }

    let mut server = fixture.server();
    let calls: Vec<Value> = (0..32).map(|_| server.receive()).collect();

    session.call(32, "issue_read", &json!({}));

    let reply = session.receive();

    assert_eq!((&reply["id"], code(&reply)), (&json!(32), -32603));
    server.answer(&calls[0]["id"], "done");
    assert!(session.receive()["id"].as_u64() < Some(32));
    session.call(32, "issue_read", &json!({}));
    server.receive();
}

#[test]
fn the_call_after_a_lost_server_reaches_a_new_one() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    session.call(1, "issue_read", &json!({}));

    let mut server = fixture.server();

    server.receive();
    drop(server);

    let reply = session.receive();

    assert_eq!((&reply["id"], code(&reply)), (&json!(1), -32603));
    assert!(fixture.server_unasked());

    session.call(2, "list_issues", &json!({}));

    let mut server = fixture.server();
    let call = server.receive();

    assert_eq!(call["params"]["name"], "list_issues");
    server.answer(&call["id"], "two");
    assert_eq!(session.receive(), result(2, "two"));
}

#[test]
fn an_answer_over_4_mib_or_no_json_is_an_error() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    for line in [
        "x".repeat((4 << 20) + 1),
        r#"{"jsonrpc":"2.0","id":2,"id":2,"result":{}}"#.into(),
    ] {
        session.call(1, "issue_read", &json!({}));

        let mut server = fixture.server();

        server.receive();
        // The filter may close the connection before it has read the whole line.
        let _ = writeln!(server.0.get_mut(), "{line}");
        assert_eq!(code(&session.receive()), -32603);
    }
}

#[test]
fn a_server_that_closes_before_the_handshake_did_not_start() {
    let fixture = Fixture::new();
    let mut session = fixture.session();
    let reason = "the GitHub server on the host did not start; its token file may be missing or \
                  wrong, see journalctl --user -u 'claude-github-server@*'";

    session.call(1, "issue_read", &json!({}));
    drop(fixture.accept());

    let reply = session.receive();

    assert_eq!(code(&reply), -32603);
    assert_eq!(
        reply["error"]["message"],
        format!("github-mcp-filter: {reason}")
    );
    assert!(
        fixture
            .log
            .logged(&format!("claude-jail-test error issue_read: \"{reason}\""))
    );

    session.request(&json!(2), "tools/list", &json!({}));
    drop(fixture.accept());
    assert_eq!(session.receive()["id"], 2);
    assert!(
        fixture
            .log
            .logged(&format!("claude-jail-test error tools: \"{reason}\""))
    );
}

#[test]
fn a_server_of_another_version_is_not_used() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    session.call(1, "issue_read", &json!({}));

    let mut server = fixture.accept();
    let id = server.receive()["id"].clone();

    server.send(&json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": "2"}}));
    assert_eq!(code(&session.receive()), -32603);
    assert_eq!(server.next(), None);
}

#[test]
fn a_late_call_is_cancelled_at_a_server_that_still_talks() {
    let fixture = Fixture::start(100, |_, _| None);
    let mut session = fixture.session();

    session.call(1, "issue_read", &json!({}));

    let mut server = fixture.server();
    let id = server.receive()["id"].clone();

    server.send(&json!({"jsonrpc": "2.0", "method": "notifications/message"}));
    assert_eq!(code(&session.receive()), -32603);

    let cancelled = server.receive();

    assert_eq!(cancelled["method"], "notifications/cancelled");
    assert_eq!(cancelled["params"], json!({"requestId": id}));

    session.call(2, "issue_read", &json!({}));

    let id = server.receive()["id"].clone();

    server.answer(&id, "two");
    assert_eq!(session.receive(), result(2, "two"));
}

#[test]
fn a_server_that_hangs_is_replaced() {
    let fixture = Fixture::start(50, |_, _| None);
    let mut session = fixture.session();

    session.call(1, "issue_read", &json!({}));

    let mut hung = fixture.server();

    hung.receive();
    assert_eq!(code(&session.receive()), -32603);

    // The cancellation may still be sent before the connection ends.
    while hung.next().is_some() {}

    session.call(2, "issue_read", &json!({}));

    let mut server = fixture.server();
    let id = server.receive()["id"].clone();

    server.answer(&id, "two");
    assert_eq!(session.receive(), result(2, "two"));
}

#[test]
fn a_session_that_stops_reading_is_closed() {
    let fixture = Fixture::start(100, |_, _| None);
    let mut session = fixture.session();

    session.call(1, "issue_read", &json!({}));

    let mut server = fixture.server();
    let id = server.receive()["id"].clone();

    server.answer(&id, &"x".repeat(3 << 20));
    assert!(
        fixture
            .log
            .logged("claude-jail-test error connection: timed out")
    );
}

#[test]
fn a_closed_session_ends_its_own_calls_and_its_wait_only() {
    let fixture = Fixture::start(50, |_, _| {
        Some((
            200,
            json!({"id": 1, "status": "queued", "conclusion": null}),
        ))
    });
    let mut session = fixture.session();
    let mut other = fixture.session();

    session.call(1, "issue_read", &json!({}));

    let mut server = fixture.server();
    let ended = server.receive()["id"].clone();

    session.call(
        2,
        "wait_for_run",
        &json!({"owner": "o", "repo": "r", "run_id": 1}),
    );
    assert!(wait_until(|| !fixture.requests().is_empty(), WAIT));
    other.call(1, "list_issues", &json!({}));

    let id = server.receive()["id"].clone();

    session.0.get_ref().shutdown(Shutdown::Write).unwrap();
    assert_eq!(server.receive()["params"], json!({"requestId": ended}));
    assert_eq!(session.next(), None);
    server.answer(&id, "other");
    assert_eq!(other.receive(), result(1, "other"));
    assert!(fixture.server_unasked());

    let polls = fixture.requests().len();

    thread::sleep(Duration::from_secs(2));
    assert_eq!(fixture.requests().len(), polls);
}
