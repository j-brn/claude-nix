use std::fs;
use std::os::unix::fs::symlink;

use nix::sys::stat::{Mode, SFlag, mknod};

use crate::fixture::Launch;

#[test]
fn accepts_the_allowed_mcp_servers() {
    let ide = serde_json::json!({ "type": "http", "url": "http://127.0.0.1:1/stream" });

    for state in [
        "\n".into(),
        serde_json::json!({}).to_string(),
        serde_json::json!({
            "mcpServers": { "ide": ide },
            "projects": {
                "/a": { "mcpServers": {} },
                "/b": { "mcpServers": { "ide": ide } },
                "/c": {},
            },
        })
        .to_string(),
    ] {
        let f = Launch::new();

        fs::write(f.home.join(".claude.json"), &state).unwrap();
        assert_eq!(f.run(), (Some(7), String::new()), "{state}");
    }
}

#[test]
fn refuses_an_undeclared_or_altered_mcp_server() {
    let changed = serde_json::json!({ "type": "http", "url": "http://127.0.0.1:2/stream" });
    let added = serde_json::json!({ "type": "stdio", "command": "/bin/sh" });

    for (state, name, place) in [
        (
            serde_json::json!({ "mcpServers": { "ide": changed } }),
            "ide",
            "at user level",
        ),
        (
            serde_json::json!({ "mcpServers": { "other": added } }),
            "other",
            "at user level",
        ),
        (
            serde_json::json!({ "projects": { "/a": { "mcpServers": { "ide": changed } } } }),
            "ide",
            "for the project \"/a\"",
        ),
        (
            serde_json::json!({ "projects": { "/a": { "mcpServers": { "other": added } } } }),
            "other",
            "for the project \"/a\"",
        ),
    ] {
        let f = Launch::new();
        let path = f.home.join(".claude.json");

        fs::write(&path, state.to_string()).unwrap();
        f.assert_refused(&format!(
            "Fatal: {path:?} declares the MCP server {name:?} {place}, which the jail's \
             configuration does not allow; remove it there or declare it in the Nix \
             configuration.\n"
        ));
    }
}

#[test]
fn refuses_claude_json_it_cannot_check() {
    for (state, problem) in [
        (
            "{",
            "cannot check the MCP servers in {path}: EOF while parsing an object",
        ),
        (
            "fifo",
            "cannot check the MCP servers in {path}: not a regular file.",
        ),
        (
            "link",
            "cannot check the MCP servers in {path}: Too many levels of symbolic links",
        ),
        (
            r#"{"mcpServers": []}"#,
            "mcpServers at user level in {path} is not an object.",
        ),
        (r#"{"projects": 1}"#, "projects in {path} is not an object."),
    ] {
        let f = Launch::new();
        let path = f.home.join(".claude.json");

        match state {
            "link" => {
                fs::write(f.base.join("state.json"), "{}").unwrap();
                symlink(f.base.join("state.json"), &path).unwrap();
            }
            "fifo" => mknod(&path, SFlag::S_IFIFO, Mode::S_IRWXU, 0).unwrap(),
            _ => fs::write(&path, state).unwrap(),
        }

        let (code, stdout) = f.run();

        assert_eq!(code, Some(2), "{state}");
        assert!(
            stdout.starts_with(&format!(
                "Fatal: {}",
                problem.replace("{path}", &format!("{path:?}"))
            )),
            "{state} {stdout}"
        );
        assert!(f.run_argv().is_empty());
    }
}
