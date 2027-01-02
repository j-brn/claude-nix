use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

use crate::fixture::{Fixture, result};

const CLIENT: &str = env!("CARGO_BIN_EXE_claude-github");

fn start(fixture: &Fixture) -> Child {
    Command::new(CLIENT)
        .env("CLAUDE_GITHUB_MCP_SOCK", &fixture.socket)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn the_client_passes_lines_both_ways() {
    let fixture = Fixture::new();
    let mut client = start(&fixture);
    let mut stdin = client.stdin.take().unwrap();
    let mut stdout = BufReader::new(client.stdout.take().unwrap());
    let mut receive = || {
        let mut line = String::new();

        stdout.read_line(&mut line).unwrap();

        serde_json::from_str::<Value>(&line).unwrap()
    };

    writeln!(stdin, r#"{{"jsonrpc":"2.0","id":1,"method":"ping"}}"#).unwrap();
    assert_eq!(receive()["id"], 1);

    let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
        "name": "issue_read",
    }});

    writeln!(stdin, "{call}").unwrap();

    let mut server = fixture.server();
    let id = server.receive()["id"].clone();
    let long = "x".repeat(1 << 20);

    server.answer(&id, &long);
    assert_eq!(receive(), result(2, &long));

    drop(stdin);
    assert!(client.wait().unwrap().success());
}

#[test]
fn the_client_ends_with_its_input_after_the_last_reply() {
    let fixture = Fixture::new();
    let mut client = start(&fixture);
    let mut replies = String::new();
    let requests: String = (0..500)
        .map(|id| {
            format!(
                "{}\n",
                json!({"jsonrpc": "2.0", "id": id, "method": "ping"})
            )
        })
        .collect();

    client
        .stdin
        .take()
        .unwrap()
        .write_all(requests.as_bytes())
        .unwrap();
    client
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut replies)
        .unwrap();
    assert!(client.wait().unwrap().success());
    assert_eq!(replies.lines().count(), 500);
}

#[test]
fn the_client_ends_with_the_filter() {
    let mut fixture = Fixture::new();
    let mut client = Command::new(CLIENT)
        .env("CLAUDE_GITHUB_MCP_SOCK", &fixture.socket)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = client.stdin.take().unwrap();

    writeln!(&stdin, r#"{{"jsonrpc":"2.0","id":1,"method":"ping"}}"#).unwrap();
    client
        .stdout
        .as_mut()
        .unwrap()
        .read_exact(&mut [0; 1])
        .unwrap();
    fixture.served.child.kill().unwrap();
    fixture.served.child.wait().unwrap();

    let output = client.wait_with_output().unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "claude-github: the filter closed the connection\n"
    );
    drop(stdin);
}

#[test]
fn without_a_filter_the_client_says_why() {
    for (socket, reason) in [
        ("", "claude-github: GitHub is not available here"),
        (
            "/nonexistent",
            "claude-github: the filter cannot be reached",
        ),
    ] {
        let output = Command::new(CLIENT)
            .env("CLAUDE_GITHUB_MCP_SOCK", socket)
            .stdin(Stdio::null())
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).starts_with(reason));
    }
}
