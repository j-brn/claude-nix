use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use serde_json::json;

use crate::fixture::{FILTER, Fixture, UNIT, code, said};
use crate::list::names;
use crate::writes::{GitHub, HEAD, dispatch, merge, of_run};

#[test]
fn the_socket_is_private_and_gone_after_sigterm() {
    let mut fixture = Fixture::new();
    let mode = fs::metadata(&fixture.socket).unwrap().permissions().mode();
    let mut session = fixture.session();

    assert_eq!(mode & 0o777, 0o700);
    session.call(1, "issue_read", &json!({}));

    let mut server = fixture.server();

    server.receive();

    let pid = fixture.served.child.id().to_string();

    assert!(
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success()
    );
    assert!(fixture.served.child.wait().unwrap().success());
    assert!(!fixture.socket.exists());
    assert_eq!(server.next(), None);
}

#[test]
fn a_connection_over_the_limit_is_closed() {
    let fixture = Fixture::new();
    let mut sessions: Vec<_> = (0..8).map(|_| fixture.session()).collect();

    assert!(sessions.iter_mut().all(|session| session.is_quiet()));
    assert_eq!(fixture.session().next(), None);
    assert!(
        fixture
            .log
            .logged("claude-jail-test refused reason=connections")
    );
}

#[test]
fn a_socket_that_cannot_be_bound_is_an_error() {
    let output = Command::new(FILTER)
        .args(["serve", "--server", "/s", "--proxy", "/p"])
        .args(["--zenity", "/z", "--prompt-timeout", "1"])
        .args(["/nonexistent/filter", "unit"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("github-mcp-filter: "));
}

#[test]
fn a_child_session_has_no_writes() {
    let fixture = GitHub::new().spawn(&["--child"]);
    let mut session = fixture.session();

    fs::remove_file(fixture.dir.join("server")).unwrap();
    session.request(&json!(1), "tools/list", &json!({}));
    assert_eq!(names(&session.receive()), ["wait_for_run"]);

    for (tool, arguments) in [
        ("merge_pull_request", merge()),
        ("run_workflow", dispatch()),
        ("rerun_workflow_run", of_run()),
        ("cancel_workflow_run", of_run()),
    ] {
        session.call(2, tool, &arguments);

        let reply = session.receive();

        assert_eq!(code(&reply), -32602);
        assert_eq!(said(&reply), format!("tool \"{tool}\" is not allowed"));
    }

    session.request(&json!(3), "initialize", &json!({}));

    let instructions = session.receive()["result"]["instructions"].to_string();

    assert!(!instructions.contains("erg"), "{instructions}");

    for words in [
        &["revoke"][..],
        &["grant", "away", "60"],
        &["grant", "attended", "60", "merge o/r#5 squash"],
    ] {
        assert_eq!(fixture.client(words).status.code(), Some(125));
    }

    assert_eq!(fixture.requests(), [""; 0]);
}

#[test]
fn the_command_line_of_claude_jail_is_accepted() {
    let fixture = GitHub::new().spawn(&["--meta", "task-1"]);
    let mut session = fixture.session();

    session.request(&json!(1), "initialize", &json!({}));
    assert!(
        session.receive()["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("Merging a pull request")
    );
    fixture.ask("cancel_workflow_run", &of_run());
    fixture.ask("rerun_workflow_run", &of_run());
    assert!(fixture.zenity.prompts()[0].starts_with(&format!(
        "Claude jail {UNIT}, the meta orchestrator of task task-1,\nasks to rerun all jobs"
    )));
    assert!(fixture.log.logged(&format!(
        "{UNIT} asked meta=task-1 rerun o/r 7 failed-jobs-only=false sha={HEAD}"
    )));

    let both = Command::new(FILTER)
        .args(["serve", "--server", "/s", "--proxy", "/p", "--zenity", "/z"])
        .args(["--prompt-timeout", "1", "--meta", "t", "--child", "/l", "u"])
        .output()
        .unwrap();

    assert_eq!(both.status.code(), Some(2));
}
