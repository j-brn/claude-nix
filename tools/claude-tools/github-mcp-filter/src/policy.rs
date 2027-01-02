//! Which tools of GitHub's server the session gets, and the rebuilding of calls and results.

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::protocol::RpcError;
use crate::repository::{is_name, is_owner, is_segment};

const DEFAULT_TAIL: u64 = 200;
const MAX_TAIL: u64 = 2000;

/// The name of `tool` if it is one of the read tools, which Nix reads from the same file.
pub(crate) fn read_tool(tool: &str) -> Option<&'static str> {
    include_str!("read-tools")
        .lines()
        .find(|name| *name == tool)
}

/// The parameters in JSON that the read tool `name` is called with at GitHub's server.
pub(crate) fn read_params(name: &str, arguments: Map<String, Value>) -> Result<String, String> {
    let arguments = Value::Object(read_arguments(name, arguments)?);

    Ok(format!(r#"{{"name":"{name}","arguments":{arguments}}}"#))
}

fn read_arguments(
    name: &str,
    mut arguments: Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    check_path(&arguments)?;

    if name == "get_job_logs" {
        let tail = match arguments.get("tail_lines") {
            None => Some(DEFAULT_TAIL),
            Some(tail) => tail.as_u64().filter(|tail| (1..=MAX_TAIL).contains(tail)),
        };
        let tail = tail.ok_or(format!(
            "tail_lines must be an integer from 1 to {MAX_TAIL}"
        ))?;

        arguments.insert("tail_lines".into(), tail.into());
        // Without the content, the result is a link that works without the token.
        arguments.insert("return_content".into(), true.into());
    }

    Ok(arguments)
}

/// Checks the arguments that GitHub's server puts into the path of a request unescaped, where `..`
/// would lead to another endpoint. It sends all others in the query or in the body.
fn check_path(arguments: &Map<String, Value>) -> Result<(), String> {
    for key in ["owner", "repo", "resource_id"] {
        let Some(value) = arguments.get(key) else {
            continue;
        };
        let valid = value.as_str().is_some_and(|text| match key {
            "owner" => is_owner(text),
            "repo" => is_name(text),
            _ => is_segment(text),
        });

        if !valid {
            return Err(format!("{key} has a wrong type or characters not allowed"));
        }
    }

    Ok(())
}

/// Reads the arguments of one of the filter's own tools. `T` has to refuse unknown fields.
pub(crate) fn typed<T: DeserializeOwned>(arguments: Map<String, Value>) -> Result<T, String> {
    // An optional field would take null for a missing one.
    if arguments.values().any(Value::is_null) {
        return Err("an argument must not be null".into());
    }

    serde_json::from_value(Value::Object(arguments)).map_err(|e| e.to_string())
}

/// The read tools among the `tools` GitHub's server lists, each with its known fields only.
pub(crate) fn read_tools(tools: &[Value]) -> impl Iterator<Item = Value> {
    tools.iter().filter_map(|tool| {
        let name = read_tool(tool["name"].as_str()?)?;
        let mut rebuilt = json!({
            "name": name,
            "description": tool["description"].as_str()?,
            "inputSchema": tool["inputSchema"].as_object()?,
        });

        if let Some(annotations) = tool["annotations"].as_object() {
            rebuilt["annotations"] = json!(annotations);
        }

        if name == "get_job_logs"
            && let Some(Value::Object(properties)) = rebuilt.pointer_mut("/inputSchema/properties")
        {
            properties.remove("return_content");
            properties.insert(
                "tail_lines".into(),
                json!({
                    "type": "integer",
                    "description": "Number of lines to return from the end of each log",
                    "default": DEFAULT_TAIL,
                    "minimum": 1,
                    "maximum": MAX_TAIL,
                }),
            );
        }

        strip_meta(&mut rebuilt);

        Some(rebuilt)
    })
}

/// The outcome in an answer of GitHub's server, without what only the server and a client may know.
pub(crate) fn outcome(mut answer: Map<String, Value>) -> Result<Map<String, Value>, RpcError> {
    if let Some(error) = answer.get("error") {
        return Err(match (error["code"].as_i64(), error["message"].as_str()) {
            (Some(code), Some(message)) => RpcError {
                code,
                message: message.into(),
            },
            _ => malformed(),
        });
    }

    let Some(mut result) = answer.remove("result") else {
        return Err(malformed());
    };

    strip_meta(&mut result);

    match result {
        Value::Object(result) => Ok(result),
        _ => Err(malformed()),
    }
}

/// The result of a tool call, which has to be a final one.
pub(crate) fn tool_result(mut result: Map<String, Value>) -> Result<Value, RpcError> {
    if result.get("resultType").is_some_and(|t| t != "complete") {
        let text = "GitHub's MCP server asked for input, which it does not get";

        return Err(RpcError::internal(text));
    }

    if !result.get("content").is_some_and(Value::is_array) {
        return Err(malformed());
    }

    result.retain(|key, _| matches!(key.as_str(), "content" | "structuredContent" | "isError"));

    Ok(Value::Object(result))
}

/// Text as the result of a tool call.
pub(crate) fn text_result(text: &str) -> Value {
    json!({"content": [{"type": "text", "text": text}]})
}

fn malformed() -> RpcError {
    RpcError::internal("GitHub's MCP server sent a malformed answer")
}

fn strip_meta(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.remove("_meta");
            fields.values_mut().for_each(strip_meta);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_meta),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn job_logs_are_returned_with_a_bounded_number_of_lines() {
        let sent = |arguments| read_arguments("get_job_logs", object(arguments)).map(Value::Object);

        assert_eq!(
            sent(json!({"job_id": 1, "return_content": false})),
            Ok(json!({"job_id": 1, "return_content": true, "tail_lines": 200}))
        );
        assert_eq!(
            sent(json!({"tail_lines": 2000})),
            Ok(json!({"return_content": true, "tail_lines": 2000}))
        );

        for tail in [
            json!(0),
            json!(-1),
            json!(2001),
            json!(5.0),
            json!("5"),
            json!(null),
            json!([5]),
        ] {
            assert!(sent(json!({"tail_lines": tail})).is_err(), "{tail}");
        }
    }

    #[test]
    fn what_becomes_part_of_a_path_cannot_leave_its_place() {
        for (arguments, valid) in [
            (json!({}), true),
            (json!({"owner": "mona_corp"}), true),
            (json!({"repo": ".github"}), true),
            (
                json!({"owner": "o", "repo": "r", "resource_id": "ci-1_a.yaml"}),
                true,
            ),
            (
                json!({"query": "../x", "after": "a/b", "head": "o:a/../b"}),
                true,
            ),
            (json!({"owner": ".."}), false),
            (json!({"owner": ""}), false),
            (json!({"owner": null, "repo": "r"}), false),
            (json!({"repo": ".."}), false),
            (json!({"repo": "r/../s"}), false),
            (json!({"repo": ["r"]}), false),
            (json!({"resource_id": ""}), false),
            (json!({"resource_id": "."}), false),
            (json!({"resource_id": ".."}), false),
            (json!({"resource_id": "../../contents/a"}), false),
            (json!({"resource_id": "a%2fb"}), false),
            (json!({"resource_id": "1?a=b"}), false),
            (json!({"resource_id": 1}), false),
        ] {
            let checked = read_arguments("actions_get", object(arguments.clone()));

            assert_eq!(checked.is_ok(), valid, "{arguments}");
        }
    }

    #[test]
    fn a_result_loses_its_meta_at_every_depth() {
        let answer = json!({"result": {
            "_meta": {"a": 1},
            "content": [{"type": "text", "text": "_meta", "_meta": {"b": 1}}],
            "structuredContent": {"c": {"_meta": 1, "d": 2}},
            "resultType": "complete",
            "ttlMs": 1,
        }});

        assert_eq!(
            outcome(object(answer)).and_then(tool_result),
            Ok(json!({
                "content": [{"type": "text", "text": "_meta"}],
                "structuredContent": {"c": {"d": 2}},
            }))
        );
    }

    #[test]
    fn answers_without_a_final_result_are_errors() {
        for answer in [
            json!({}),
            json!({"result": null}),
            json!({"result": {}}),
            json!({"result": {"content": "text"}}),
            json!({"result": {"content": [], "resultType": "input_required"}}),
            json!({"error": "text"}),
            json!({"error": {"code": 1}}),
        ] {
            assert!(
                outcome(object(answer.clone()))
                    .and_then(tool_result)
                    .is_err(),
                "{answer}"
            );
        }
    }
}
