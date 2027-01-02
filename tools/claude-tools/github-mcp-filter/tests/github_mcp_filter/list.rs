use std::fs;

use serde_json::{Value, json};

use crate::fixture::Fixture;

pub(crate) fn names(reply: &Value) -> Vec<&str> {
    let tools = reply["result"]["tools"].as_array().unwrap();

    tools.iter().map(|t| t["name"].as_str().unwrap()).collect()
}

const OWN: [&str; 5] = [
    "wait_for_run",
    "merge_pull_request",
    "run_workflow",
    "rerun_workflow_run",
    "cancel_workflow_run",
];

fn tool(name: &str) -> Value {
    json!({
        "name": name,
        "title": "dropped",
        "description": "d",
        "inputSchema": {"type": "object", "properties": {"return_content": {"type": "boolean"}}},
        "annotations": {"readOnlyHint": true, "_meta": 1},
        "outputSchema": {},
        "_meta": {"ui": 1},
    })
}

#[test]
fn the_list_has_the_read_tools_of_all_pages_and_the_filter_s_own() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    session.request(&json!(1), "tools/list", &json!({"cursor": "ignored"}));

    let mut server = fixture.server();
    let first = server.receive();

    assert_eq!(first["params"], json!({}));
    server.send(&json!({"jsonrpc": "2.0", "id": first["id"], "result": {
        "tools": [tool("issue_read"), tool("issue_write"), tool("wait_for_run"), 1, {}],
        "nextCursor": "c",
    }}));

    let second = server.receive();

    assert_eq!(second["params"], json!({"cursor": "c"}));
    server.send(&json!({"jsonrpc": "2.0", "id": second["id"], "result": {
        "tools": [tool("get_job_logs"), tool("merge_pull_request"), {"name": "list_issues"}],
    }}));

    let reply = session.receive();

    assert_eq!(
        names(&reply),
        [&["issue_read", "get_job_logs"], &OWN[..]].concat()
    );
    assert_eq!(reply["result"].as_object().unwrap().len(), 1);

    let tools = &reply["result"]["tools"];

    assert_eq!(
        tools[0],
        json!({
            "name": "issue_read",
            "description": "d",
            "inputSchema": {"type": "object", "properties": {"return_content": {"type": "boolean"}}},
            "annotations": {"readOnlyHint": true},
        })
    );

    let logs = &tools[1]["inputSchema"]["properties"];

    assert!(!tools[2].to_string().contains("missing"));
    assert_eq!(logs["return_content"], Value::Null);
    assert_eq!(logs["tail_lines"]["maximum"], 2000);
}

#[test]
fn without_github_s_server_the_own_tools_are_listed() {
    let fixture = Fixture::new();

    fs::remove_file(fixture.dir.join("server")).unwrap();

    let mut session = fixture.session();

    session.request(&json!(1), "tools/list", &json!({}));

    let reply = session.receive();
    let description = reply["result"]["tools"][0]["description"].as_str().unwrap();

    assert_eq!(names(&reply), OWN);
    assert!(description.contains("are missing, since \"GitHub's MCP server cannot be reached"));
    assert!(description.ends_with("; reconnect this MCP server to try again."));
    assert!(fixture.log.logged(
        "claude-jail-test error tools: \"GitHub's MCP server cannot be reached: No such file or \
         directory (os error 2)\""
    ));
}

#[test]
fn a_list_without_end_is_cut() {
    let fixture = Fixture::new();
    let mut session = fixture.session();

    session.request(&json!(1), "tools/list", &json!({}));

    let mut server = fixture.server();

    for _ in 0..10 {
        let id = server.receive()["id"].clone();

        server.send(&json!({"jsonrpc": "2.0", "id": id, "result": {
            "tools": [], "nextCursor": "again",
        }}));
    }

    assert_eq!(names(&session.receive()), OWN);
    assert!(
        fixture
            .log
            .logged("claude-jail-test error tools: the list was cut")
    );
}
