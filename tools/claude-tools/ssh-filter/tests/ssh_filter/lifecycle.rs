use std::fs;
use std::os::unix::fs::MetadataExt;
use std::process::{Command, Stdio};

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use test_support::wait_until;

use crate::fixture::{Filter, IDENTITIES_ANSWER, SSH_FILTER};

#[test]
fn socket_is_private_to_the_owner() {
    let f = Filter::start("confirm");

    assert_eq!(f.request(&[11]), IDENTITIES_ANSWER);
    assert_eq!(fs::metadata(&f.sock).unwrap().mode() & 0o777, 0o700);
}

#[test]
fn usage() {
    let status = |args: &[&str]| {
        Command::new(SSH_FILTER)
            .args(args)
            .output()
            .unwrap()
            .status
            .code()
    };

    let args = |timeout: &'static str, mode: &'static str| {
        [
            "--zenity",
            "z",
            "--prompt-timeout",
            timeout,
            "--known-hosts",
            "k",
            mode,
            "a",
            "b",
            "c",
            "d",
        ]
    };

    let full = args("60", "auto");

    for args in [
        &args("60", "off")[..],
        &args("soon", "auto"),
        &args("-1", "auto"),
        &args("0", "auto"),
        &[&full[..2], &full[4..]].concat(),
        &[&full[..4], &full[6..]].concat(),
        &full[..7],
        &full[6..],
    ] {
        assert_eq!(status(args), Some(2));
    }

    assert_eq!(
        status(&[
            "--zenity",
            "z",
            "--prompt-timeout",
            "60",
            "--known-hosts",
            "/nonexistent",
            "auto",
            "a",
            "b",
            "c",
            "d"
        ]),
        Some(1)
    );
}

#[test]
fn shutdown_removes_socket() {
    let mut f = Filter::start("auto");

    kill(Pid::from_raw(f.server.child.id() as i32), Signal::SIGTERM).unwrap();

    let mut status = None;

    assert!(wait_until(
        || {
            status = f.server.child.try_wait().unwrap();
            status.is_some()
        },
        5
    ));
    assert_eq!(status.unwrap().code(), Some(0));
    assert!(!f.sock.exists());
}

#[test]
fn prompt_without_a_terminal_exits_1_silently() {
    let out = Command::new(SSH_FILTER)
        .args(["prompt", "/nonexistent/prompt.sock"])
        .stdin(Stdio::null())
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
}
