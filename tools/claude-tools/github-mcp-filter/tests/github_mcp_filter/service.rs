use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use serde_json::json;

use crate::fixture::{FILTER, Fixture};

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
        .args(["/nonexistent/filter", "unit"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("github-mcp-filter: "));
}
