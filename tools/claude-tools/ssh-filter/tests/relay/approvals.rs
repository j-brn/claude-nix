use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;

use host_service::boottime;
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use test_support::wait_until;

use crate::fixture::{GRANT, Relay, SSH_FILTER, UNIT, granting, write_grant};

const ENTRY: [&str; 4] = ["git.example.com", "o/r.git", "main", "2"];

#[test]
fn approved_request_writes_the_grant_and_a_revoke_removes_it() {
    let f = Relay::with_grant(true, "");
    let deadline = boottime().as_secs() + 30 * 60;
    let out = f.control(&[&["request", "30"], &ENTRY[..]].concat());

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(out.stderr.is_empty());
    assert_eq!(
        f.zenity.prompts(),
        [
            "Claude task task-1230-0547 and its child sessions ask to push for 30 min\n\
             without another prompt:\n\
             2 pushes: git.example.com o/r.git main\n\
             The host cannot tell a force push from a fast-forward."
        ]
    );
    assert!(f.zenity.args().contains(&"--no-wrap".to_owned()));

    let grant = f.grant().unwrap();
    let (until, entries) = grant.split_once('\n').unwrap();

    assert!((deadline..deadline + 60).contains(&until.parse().unwrap()));
    assert_eq!(entries, "git.example.com o/r.git main 2\n");
    assert!(f.log.last_log(&format!(
        "{UNIT} grant 30min git.example.com o/r.git main 2 - allowed"
    )));

    assert_eq!(f.control(&["revoke"]).status.code(), Some(0));
    assert_eq!(f.grant(), None);
    assert!(f.log.last_log(&format!("{UNIT} revoke - - allowed")));
    assert_eq!(f.control(&["revoke"]).status.code(), Some(0));
    assert!(f.file("fallback-args").is_empty());
}

#[test]
fn request_that_is_not_approved_writes_nothing() {
    let f = Relay::with_grant(true, "");
    let long = "p".repeat(3000);

    f.zenity.set("answer", "1");

    let denied = f.control(&[&["request", "30"], &ENTRY[..]].concat());

    assert_eq!(denied.status.code(), Some(1));
    assert_eq!(denied.stderr, b"denied\n");
    assert_eq!(f.grant(), None);
    assert!(f.log.last_log(&format!(
        "{UNIT} grant 30min git.example.com o/r.git main 2 - denied"
    )));

    f.zenity.set("answer", "0");

    // Too long for a dialog, and there is no terminal.
    let undecided = f.control(&["request", "30", "git.example.com", &long, "main", "1"]);

    assert_eq!(undecided.status.code(), Some(3));
    assert_eq!(f.zenity.prompts().len(), 1);
    assert_eq!(f.grant(), None);
}

#[test]
fn request_without_a_terminal_and_a_display_is_undecided() {
    let f = Relay::spawn(true, false, |command, base| {
        write_grant(&base.join(GRANT), "");
        command
            .arg("--push-grant")
            .arg(base.join(GRANT))
            .arg("--push-grant-owner")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY");
    });
    let out = f.control(&[&["request", "30"], &ENTRY[..]].concat());

    assert_eq!(out.status.code(), Some(3));
    assert_eq!(
        out.stderr,
        b"undecided, no terminal could show the question\n"
    );
    assert_eq!(f.grant(), None);
    assert!(f.zenity.prompts().is_empty());
}

#[test]
fn client_that_left_during_the_prompt_gets_no_grant() {
    let f = Relay::with_grant(true, "");

    f.zenity.hold_prompt();

    let args = [&["--push-grant", "request", "30"], &ENTRY[..]].concat();
    let mut client = f.client(&args, None).spawn().unwrap();

    assert!(f.zenity.entered());
    client.kill().unwrap();
    client.wait().unwrap();
    f.zenity.set("release", "");

    assert!(f.log.last_log(&format!(
        "{UNIT} grant 30min git.example.com o/r.git main 2 - refused"
    )));
    assert_eq!(f.grant(), None);
}

#[test]
fn request_outside_the_limits_is_refused_without_a_prompt() {
    let f = Relay::with_grant(true, "");
    let branches: Vec<String> = (0..9).map(|i| format!("b{i}")).collect();
    let nine: Vec<&str> = branches
        .iter()
        .flat_map(|branch| ["git.example.com", "r", branch, "1"])
        .collect();

    for args in [
        &[][..],
        &["revoke", "now"],
        &["request"],
        &["request", "0"],
        &["request", "1441"],
        &["request", "30", "unlisted.example.com", "r", "main", "1"],
        &["request", "30", "git.example.com", "r", "a..b", "1"],
        &["request", "30", "git.example.com", "r", "main", "0"],
        &[&["request", "30"], &nine[..]].concat(),
        &[&["request", "30"], &ENTRY[..], &ENTRY[..]].concat(),
    ] {
        let out = f.control(args);

        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(!out.stderr.is_empty());
        assert!(f.log.last_log(&format!("{UNIT} grant - - refused")));
    }

    assert!(f.zenity.prompts().is_empty());
    assert_eq!(f.grant(), None);
}

#[test]
fn request_without_entries_needs_no_prompt() {
    let f = Relay::with_grant(true, "");

    assert_eq!(f.control(&["request", "30"]).status.code(), Some(0));
    assert!(f.zenity.prompts().is_empty());
    assert_eq!(f.grant().unwrap().lines().count(), 1);
    assert!(f.log.last_log(&format!("{UNIT} grant 30min - empty")));
}

#[test]
fn request_while_a_grant_exists_is_refused_without_a_prompt() {
    // Also one that expired.
    for grant in [granting("git.example.com o/r.git main 1"), "1\n".to_owned()] {
        let f = Relay::owner_with_grant(&grant);

        for entry in [&ENTRY[..], &[]] {
            let out = f.control(&[&["request", "30"], entry].concat());

            assert_eq!(out.status.code(), Some(1));
            assert_eq!(out.stderr, b"a grant exists, revoke it first\n");
        }

        assert!(f.log.last_log(&format!("{UNIT} grant 30min - refused")));
        assert!(f.zenity.prompts().is_empty());
        assert_eq!(f.grant().unwrap(), grant);
    }
}

#[test]
fn revoke_cancels_a_request_that_is_at_its_prompt() {
    let f = Relay::with_grant(true, "");

    f.zenity.hold_prompt();

    let args = [&["--push-grant", "request", "30"], &ENTRY[..]].concat();
    let client = f.client(&args, None).spawn().unwrap();

    assert!(f.zenity.entered());
    assert_eq!(f.control(&["revoke"]).status.code(), Some(0));
    f.zenity.set("release", "");

    let out = client.wait_with_output().unwrap();

    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stderr, b"revoked meanwhile\n");
    assert_eq!(f.grant(), None);
    assert!(f.log.last_log(&format!(
        "{UNIT} grant 30min git.example.com o/r.git main 2 - refused"
    )));
}

#[test]
fn only_the_owner_requests_and_revokes() {
    let grant = granting("git.example.com o/r.git main 1");
    let child = Relay::with_grant(false, &grant);
    let without = Relay::start();

    for f in [&child, &without] {
        for args in [&["revoke"][..], &[&["request", "30"], &ENTRY[..]].concat()] {
            assert_eq!(f.control(args).status.code(), Some(2), "{args:?}");
            assert!(f.log.last_log(&format!("{UNIT} grant - - refused")));
        }

        assert!(f.zenity.prompts().is_empty());
        assert!(f.file("fallback-args").is_empty());
    }

    assert_eq!(child.grant().unwrap(), grant);
}

#[test]
fn control_request_never_falls_back_to_ssh() {
    let f = Relay::start();
    let socket = f.sock.with_file_name("other.sock");
    let listener = UnixListener::bind(&socket).unwrap();

    // One relay declines as one that does not know the request does, the next one just ends.
    thread::spawn(move || {
        for reply in [&b"d"[..], b""] {
            let (mut conn, _) = listener.accept().unwrap();

            conn.read_exact(&mut [0; 4]).unwrap();
            conn.read_exact(&mut [0; b"\0--push-grant\0revoke\0".len()])
                .unwrap();
            conn.write_all(reply).unwrap();
        }
    });

    for socket in [
        Some(&socket),
        Some(&socket),
        Some(&f.base.join("absent.sock")),
        None,
    ] {
        let mut client = f.client(&["--push-grant", "revoke"], None);

        match socket {
            Some(socket) => client.env("CLAUDE_SSH_FETCH_SOCK", socket),
            None => client.env_remove("CLAUDE_SSH_FETCH_SOCK"),
        };

        let out = client.stdin(Stdio::null()).output().unwrap();

        assert_eq!(out.status.code(), Some(2), "{socket:?}");
        assert!(!out.stderr.is_empty());
        assert!(f.file("fallback-args").is_empty());
    }
}

#[test]
fn owner_removes_the_grant_at_start_and_shutdown_and_a_child_never() {
    for owner in [true, false] {
        let grant = granting("git.example.com o/r.git main 1");
        let mut f = Relay::with_grant(owner, &grant);

        assert_eq!(f.grant().is_none(), owner);
        write_grant(&f.base.join(GRANT), &grant);
        kill(Pid::from_raw(f.server.child.id() as i32), Signal::SIGTERM).unwrap();
        assert_eq!(f.server.child.wait().unwrap().code(), Some(0));
        assert_eq!(f.grant().is_none(), owner);
    }
}

#[test]
fn owner_that_cannot_remove_a_stale_grant_does_not_start() {
    let f = Relay::start();
    let grant = f.base.join(GRANT);
    let socket = f.sock.with_file_name("second.sock");

    write_grant(&grant.join("x"), "");
    assert_eq!(start(&f, &["--push-grant-owner"], &grant, &socket), Some(1));
    assert!(!socket.exists());
    assert!(fs::metadata(&grant).unwrap().is_dir());
}

#[test]
fn grant_flags_are_checked() {
    let f = Relay::start();
    let socket = f.sock.with_file_name("second.sock");

    assert_eq!(start(&f, &[], "grants/x".as_ref(), &socket), Some(2));

    let alone = Command::new(SSH_FILTER)
        .args(["--push-grant-owner", "--zenity", "z", "--prompt-timeout"])
        .args(["1", "--known-hosts", "/nonexistent", "auto", "a", "b", "c"])
        .arg("d")
        .output()
        .unwrap();

    assert_eq!(alone.status.code(), Some(2));
}

// The exit status of another filter with the grant file `grant`, which must not come up.
fn start(f: &Relay, flags: &[&str], grant: &Path, socket: &Path) -> Option<i32> {
    let mut child = Command::new(SSH_FILTER)
        .args(flags)
        .arg("--push-grant")
        .arg(grant)
        .args(["--zenity", "z", "--prompt-timeout", "1", "--known-hosts"])
        .arg(f.base.join("known_hosts"))
        .arg("auto")
        .arg(socket)
        .arg(&f.upstream)
        .args([UNIT, "/repo"])
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut status = None;

    wait_until(
        || {
            status = child.try_wait().unwrap();
            status.is_some()
        },
        10,
    );

    if status.is_none() {
        child.kill().unwrap();
        child.wait().unwrap();
    }

    status.and_then(|status| status.code())
}
