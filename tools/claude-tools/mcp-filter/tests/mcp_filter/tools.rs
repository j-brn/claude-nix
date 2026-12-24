//! The allow list: which tools and arguments reach the IDE.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::fixture::{Fixture, Mode, fixture_tools};

const ALLOWED_TOOLS: [&str; 7] = [
    "search_symbol",
    "get_symbol_info",
    "analyze_calls",
    "get_project_modules",
    "get_project_dependencies",
    "get_all_open_file_paths",
    "get_composer_dependencies",
];

#[test]
fn allow_list_matches_fixture_schemas() {
    let f = Fixture::start();
    let tools = fixture_tools();
    let schemas: BTreeMap<&str, &Value> = tools
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| {
            (
                tool["name"].as_str().unwrap(),
                &tool["inputSchema"]["properties"],
            )
        })
        .collect();
    let main = format!("{}/src/main.rs", f.proj);
    let calls = [
        (
            "search_symbol",
            json!({"q": "a", "paths": ["src/**"], "include_external": true, "limit": 1}),
        ),
        (
            "get_symbol_info",
            json!({"filePath": main, "line": 1, "column": 1}),
        ),
        (
            "analyze_calls",
            json!({"symbolFqn": "a", "analysisKind": "INCOMING_CALLS", "depth": 1, "maxChildren": 1,
                   "maxNodes": 1, "treePath": ["a"], "childOffset": 0, "timeout": 1}),
        ),
        ("get_project_modules", json!({})),
        ("get_project_dependencies", json!({})),
        ("get_all_open_file_paths", json!({})),
        ("get_composer_dependencies", json!({"nameFilter": "a"})),
    ];

    assert_eq!(calls.each_ref().map(|(name, _)| *name), ALLOWED_TOOLS);

    for (name, mut arguments) in calls {
        arguments["projectPath"] = json!(f.proj);

        for key in arguments.as_object().unwrap().keys() {
            assert!(schemas[name].get(key).is_some(), "{name} {key}");
        }

        assert_eq!(
            f.forwarded_arguments(name, arguments.clone()),
            arguments,
            "{name}"
        );
    }
}

#[test]
fn tools_list_filtered() {
    let f = Fixture::start();

    for mode in [Mode::Json, Mode::Sse, Mode::SseChunked] {
        f.upstream.set_mode(mode);

        let (status, body) = f.rpc("tools/list", Some(json!({"cursor": "page-1", "_meta": {}})));
        let names: Vec<&str> = body["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();

        assert_eq!(status, 200, "{body}");
        assert_eq!(names, ALLOWED_TOOLS, "{body}");
        assert_eq!(body["result"]["nextCursor"], "page-2");
        assert_eq!(
            f.upstream.take_seen().pop().unwrap().body["params"],
            json!({"cursor": "page-1"})
        );
    }
}

#[test]
fn allowed_call_rebuilt() {
    let f = Fixture::start();
    let params = json!({
        "name": "get_symbol_info",
        "arguments": {"projectPath": format!("{}/", f.proj), "filePath": "src/main.rs", "line": 1, "column": 2},
        "_meta": {"progressToken": 1},
    });
    let (status, body) = f.rpc("tools/call", Some(params));

    assert_eq!(status, 200);
    assert_eq!(body["result"]["content"][0]["text"], "ok", "{body}");
    assert_eq!(
        f.upstream.take_seen()[0].body["params"],
        json!({
            "name": "get_symbol_info",
            "arguments": {"projectPath": f.proj, "filePath": format!("{}/src/main.rs", f.proj), "line": 1, "column": 2},
        })
    );
}

#[test]
fn every_allowed_tool_reaches_upstream() {
    let f = Fixture::start();
    let calls = [
        (
            "search_symbol",
            json!({"q": "main", "paths": ["src/**", "!tests/**", "**/*.rs"], "include_external": true, "limit": 5}),
        ),
        (
            "analyze_calls",
            json!({
                "symbolFqn": "a::b",
                "analysisKind": "INCOMING_CALLS",
                "depth": 2,
                "maxChildren": 3,
                "maxNodes": 4,
                "treePath": ["a", "b"],
                "childOffset": 0,
                "timeout": 10,
            }),
        ),
        ("get_project_modules", json!({})),
        ("get_project_dependencies", json!({})),
        ("get_all_open_file_paths", json!({})),
        (
            "get_composer_dependencies",
            json!({"nameFilter": "symfony"}),
        ),
    ];

    for (name, mut arguments) in calls {
        arguments["projectPath"] = json!(f.proj);

        assert_eq!(
            f.forwarded_arguments(name, arguments.clone()),
            arguments,
            "{name}"
        );
    }
}

#[test]
fn blocked_tools_never_reach_upstream() {
    let f = Fixture::start();
    let blocked = [
        json!("execute_tool"),
        json!("execute_terminal_command"),
        json!("read_file"),
        json!("apply_patch"),
        json!("open_file_in_editor"),
        json!("search_structural"),
        json!("get_structural_patterns"),
        json!(""),
        json!(5),
    ];

    for name in blocked {
        f.assert_refused(name, json!({"projectPath": f.proj, "command": "id"}));
    }

    let (_, body) = f.rpc(
        "tools/call",
        Some(json!({"arguments": {"projectPath": f.proj}})),
    );

    assert_eq!(body["error"]["code"], -32602);
    assert!(f.upstream.is_untouched());
}

#[test]
fn unknown_or_malformed_arguments_refused() {
    let f = Fixture::start();
    let project = &f.proj;

    f.assert_refused(
        "get_symbol_info",
        json!({"projectPath": project, "filePath": "src/main.rs", "file_path": "x"}),
    );
    f.assert_refused(
        "get_project_modules",
        json!({"projectPath": project, "_meta": {}}),
    );
    f.assert_refused("get_project_modules", json!([project]));
    f.assert_refused(
        "search_symbol",
        json!({"projectPath": project, "q": {"a": 1}}),
    );
    f.assert_refused("search_symbol", json!({"projectPath": project, "q": null}));
    f.assert_refused(
        "search_symbol",
        json!({"projectPath": project, "q": "a", "limit": 1.5}),
    );
    f.assert_refused(
        "analyze_calls",
        json!({"projectPath": project, "symbolFqn": "a", "analysisKind": "INCOMING_CALLS", "treePath": ["a", 1]}),
    );
    f.assert_refused(
        "analyze_calls",
        json!({"projectPath": project, "symbolFqn": "a", "analysisKind": "INCOMING_CALLS", "treePath": "a"}),
    );
}
