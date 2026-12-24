//! The allow list, the path checks and the rebuilding of requests and responses.

use std::ffi::OsStr;
use std::fs;
use std::path::Path;

use host_service::json_string;
use serde_json::{Map, Value, json};

const MAX_PATH: usize = 4096;

#[derive(Clone, Copy)]
enum Kind {
    Plain,
    Strings,
    Path,
    Globs,
}

const ALLOWED_TOOLS: &[(&str, &[(&str, Kind)])] = &[
    (
        "search_symbol",
        &[
            ("q", Kind::Plain),
            ("paths", Kind::Globs),
            ("include_external", Kind::Plain),
            ("limit", Kind::Plain),
        ],
    ),
    (
        "get_symbol_info",
        &[
            ("filePath", Kind::Path),
            ("line", Kind::Plain),
            ("column", Kind::Plain),
        ],
    ),
    (
        "analyze_calls",
        &[
            ("symbolFqn", Kind::Plain),
            ("analysisKind", Kind::Plain),
            ("depth", Kind::Plain),
            ("maxChildren", Kind::Plain),
            ("maxNodes", Kind::Plain),
            ("treePath", Kind::Strings),
            ("childOffset", Kind::Plain),
            ("timeout", Kind::Plain),
        ],
    ),
    ("get_project_modules", &[]),
    ("get_project_dependencies", &[]),
    ("get_all_open_file_paths", &[]),
    ("get_composer_dependencies", &[("nameFilter", Kind::Plain)]),
];

fn repr(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => json_string(text),
        Some(other) => other.to_string(),
        None => "null".into(),
    }
}

pub(crate) fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn normpath(text: &str) -> String {
    let parts: Vec<&str> = text
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    // POSIX leaves a leading "//" as it is, so such a path never equals its real path.
    let slashes = if text.starts_with("//") && !text.starts_with("///") {
        "//"
    } else if text.starts_with('/') {
        "/"
    } else {
        ""
    };

    format!("{slashes}{}", parts.join("/"))
}

pub(crate) fn allowed_root(root: &str) -> Result<String, String> {
    let real =
        fs::canonicalize(root).map_err(|e| format!("allowed root {}: {e}", json_string(root)))?;

    let normal = normpath(root);

    if real.as_os_str() != OsStr::new(&normal) {
        return Err(format!(
            "allowed root {} must be an absolute path without symlinks",
            json_string(root)
        ));
    }

    Ok(normal)
}

fn real_path(path: impl AsRef<Path>) -> Option<String> {
    fs::canonicalize(path)
        .ok()?
        .into_os_string()
        .into_string()
        .ok()
}

fn check_text(value: Option<&str>) -> Result<&str, String> {
    let Some(text) = value.filter(|t| !t.is_empty() && t.chars().count() <= MAX_PATH) else {
        return Err("path must be a non-empty string".into());
    };

    if text.starts_with('~')
        || ["\0", ":", "\\", "$", "!/"]
            .iter()
            .any(|bad| text.contains(bad))
    {
        return Err(format!(
            "path {} contains a forbidden character",
            json_string(text)
        ));
    }

    if text.split('/').any(|part| part == "..") {
        return Err(format!("path {} contains ..", json_string(text)));
    }

    Ok(text)
}

fn check_project(value: Option<&Value>, roots: &[String]) -> Result<String, String> {
    let text = check_text(value.and_then(Value::as_str))?;

    if !text.starts_with('/') {
        return Err("projectPath must be absolute".into());
    }

    let path = normpath(text);
    let below = roots
        .iter()
        .any(|root| path.starts_with(&format!("{root}/")));

    if real_path(&path).as_ref() != Some(&path) || !below {
        return Err(format!(
            "projectPath {} is not below an allowed root, is missing or contains a symlink",
            json_string(text)
        ));
    }

    Ok(path)
}

fn resolve_path(value: &Value, project: &str) -> Result<Value, String> {
    let text = check_text(value.as_str())?;
    let resolved = real_path(Path::new(project).join(text))
        .filter(|real| check_text(Some(real)).is_ok() && Path::new(real).starts_with(project));

    resolved.map(Value::String).ok_or_else(|| {
        format!(
            "path {} is outside the project or cannot be resolved",
            json_string(text)
        )
    })
}

fn check_glob(value: &Value) -> Result<Value, String> {
    let glob = check_text(value.as_str())?;
    let bare = glob.strip_prefix('!').unwrap_or(glob);

    if bare.starts_with(['/', '~']) || glob.contains("..") {
        return Err(format!(
            "glob {} must be relative and must not contain ..",
            json_string(glob)
        ));
    }

    Ok(value.clone())
}

fn check_argument(key: &str, kind: Kind, value: &Value, project: &str) -> Result<Value, String> {
    match (kind, value) {
        (Kind::Plain, Value::String(_) | Value::Bool(_)) => Ok(value.clone()),
        (Kind::Plain, Value::Number(n)) if n.is_i64() || n.is_u64() => Ok(value.clone()),
        (Kind::Strings, Value::Array(items)) if items.iter().all(Value::is_string) => {
            Ok(value.clone())
        }
        (Kind::Path, _) => resolve_path(value, project),
        (Kind::Globs, Value::Array(items)) => items
            .iter()
            .map(check_glob)
            .collect::<Result<_, _>>()
            .map(Value::Array),
        _ => Err(format!("argument {} has the wrong type", json_string(key))),
    }
}

fn rebuild_call(params: &Map<String, Value>, roots: &[String]) -> Result<Value, String> {
    let name = params.get("name");
    let tool = name
        .and_then(Value::as_str)
        .and_then(|name| ALLOWED_TOOLS.iter().find(|(tool, _)| *tool == name));
    let Some((name, kinds)) = tool else {
        return Err(format!("tool {} is not allowed", repr(name)));
    };
    let empty = Map::new();
    let arguments = match params.get("arguments") {
        None => &empty,
        Some(Value::Object(arguments)) => arguments,
        Some(_) => return Err("arguments must be an object".into()),
    };
    let unknown: Vec<String> = arguments
        .keys()
        .filter(|key| *key != "projectPath" && !kinds.iter().any(|(k, _)| k == key))
        .map(|key| json_string(key))
        .collect();

    if !unknown.is_empty() {
        return Err(format!(
            "arguments [{}] are not allowed for {name}",
            unknown.join(", ")
        ));
    }

    let project = check_project(arguments.get("projectPath"), roots)?;
    let mut rebuilt = Map::new();

    rebuilt.insert("projectPath".into(), Value::from(project.as_str()));

    for (key, kind) in kinds.iter() {
        if let Some(value) = arguments.get(*key) {
            rebuilt.insert(
                key.to_string(),
                check_argument(key, *kind, value, &project)?,
            );
        }
    }

    Ok(json!({"name": name, "arguments": rebuilt}))
}

pub(crate) fn rebuild_params(
    method: &str,
    params: &Map<String, Value>,
    roots: &[String],
) -> Result<Value, String> {
    match method {
        "initialize" => {
            let info = params.get("clientInfo");
            let fields = (
                params.get("protocolVersion").and_then(Value::as_str),
                info.and_then(|i| i.get("name")).and_then(Value::as_str),
                info.and_then(|i| i.get("version")).and_then(Value::as_str),
            );
            let (Some(protocol), Some(name), Some(version)) = fields else {
                return Err(
                    "initialize needs protocolVersion and clientInfo with name and version".into(),
                );
            };

            Ok(json!({
                "protocolVersion": protocol,
                "capabilities": {},
                "clientInfo": {"name": name, "version": version},
            }))
        }
        "tools/list" => Ok(match params.get("cursor") {
            Some(cursor) if cursor.is_string() => json!({"cursor": cursor}),
            _ => json!({}),
        }),
        "tools/call" => rebuild_call(params, roots),
        _ => Ok(json!({})),
    }
}

fn filter_result(method: &str, mut result: Map<String, Value>) -> Result<Value, String> {
    match method {
        "initialize" => {
            let tools = match result.get("capabilities") {
                None => None,
                Some(Value::Object(capabilities)) => {
                    capabilities.get("tools").filter(|t| t.is_object())
                }
                Some(_) => return Err("malformed upstream capabilities".into()),
            };
            let capabilities = tools.map_or(json!({}), |tools| json!({"tools": tools}));
            let mut filtered = Map::new();

            for key in ["protocolVersion", "serverInfo"] {
                if let Some(value) = result.get(key) {
                    filtered.insert(key.into(), value.clone());
                }
            }

            filtered.insert("capabilities".into(), capabilities);

            Ok(Value::Object(filtered))
        }
        "tools/list" => {
            let tools = match result.remove("tools") {
                None => Vec::new(),
                Some(Value::Array(tools)) => tools,
                Some(_) => return Err("malformed upstream tool list".into()),
            };
            let mut kept = Vec::new();

            for tool in tools {
                let Value::Object(fields) = &tool else {
                    return Err("malformed upstream tool".into());
                };
                let name = fields.get("name").and_then(Value::as_str);

                if name.is_some_and(|name| ALLOWED_TOOLS.iter().any(|(t, _)| *t == name)) {
                    kept.push(tool);
                }
            }

            let mut filtered = json!({"tools": kept});

            if let Some(cursor) = result.remove("nextCursor").filter(Value::is_string) {
                filtered["nextCursor"] = cursor;
            }

            Ok(filtered)
        }
        _ => Ok(Value::Object(result)),
    }
}

pub(crate) fn pick_response(
    content_type: &str,
    data: &[u8],
    id: &Value,
) -> Result<Map<String, Value>, String> {
    let messages: Vec<Value> = match content_type {
        "application/json" => vec![serde_json::from_slice(data).map_err(|e| e.to_string())?],
        "text/event-stream" => {
            let text = std::str::from_utf8(data)
                .map_err(|e| e.to_string())?
                .replace("\r\n", "\n");

            text.split("\n\n")
                .map(|event| {
                    event
                        .split('\n')
                        .filter_map(|line| line.strip_prefix("data:"))
                        .map(|line| line.strip_prefix(' ').unwrap_or(line))
                        .collect::<Vec<_>>()
                })
                .filter(|lines| !lines.is_empty())
                .map(|lines| serde_json::from_str(&lines.join("\n")))
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?
        }
        other => {
            return Err(format!(
                "unexpected upstream content type {}",
                json_string(other)
            ));
        }
    };

    messages
        .into_iter()
        .find_map(|message| match message {
            Value::Object(m)
                if m.get("id") == Some(id)
                    && (m.contains_key("result") || m.contains_key("error")) =>
            {
                Some(m)
            }
            _ => None,
        })
        .ok_or_else(|| "no upstream response for the request id".into())
}

pub(crate) fn rebuild_response(
    method: &str,
    id: &Value,
    mut message: Map<String, Value>,
) -> Result<Value, String> {
    if let Some(error) = message.get("error") {
        let code = error.get("code").and_then(Value::as_i64);
        let text = error.get("message").and_then(Value::as_str);
        let (Some(code), Some(text)) = (code, text) else {
            return Err("malformed upstream error".into());
        };

        return Ok(rpc_error(id, code, text));
    }

    let Some(Value::Object(result)) = message.remove("result") else {
        return Err("malformed upstream result".into());
    };

    Ok(json!({"jsonrpc": "2.0", "id": id, "result": filter_result(method, result)?}))
}
