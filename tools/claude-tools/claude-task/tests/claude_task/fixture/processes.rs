//! Running, answering and waiting for the programs under test.

use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output};

use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::pty::openpty;
use test_support::{WAIT, wait_until};

/// Whether a launcher came to answer on `sock`, which exists before it accepts connections.
pub(crate) fn accepts(sock: &Path) -> bool {
    wait_until(|| UnixStream::connect(sock).is_ok(), WAIT)
}

pub(crate) fn wait_child(child: &mut Child) -> ExitStatus {
    let mut status = None;

    assert!(wait_until(
        || {
            status = child.try_wait().unwrap();
            status.is_some()
        },
        WAIT
    ));

    status.unwrap()
}

pub(crate) fn answered(command: &mut Command, answer: &str) -> Child {
    let mut child = command.spawn().unwrap();

    // `start` may exit before it reads, closing the pipe.
    let _ = child.stdin.take().unwrap().write_all(answer.as_bytes());

    child
}

/// Runs `start` until its prompt is open, calls `while_open` with the stdout shown so far,
/// then answers and returns that stdout with the finished output.
pub(crate) fn answered_while_open(
    command: &mut Command,
    answer: &str,
    while_open: impl FnOnce(&str),
) -> (String, Output) {
    let mut child = command.spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut shown = Vec::new();
    let mut chunk = [0; 256];

    while !shown.ends_with(b"[y/N] ") {
        let count = stdout.read(&mut chunk).unwrap();

        assert_ne!(count, 0, "no prompt: {}", String::from_utf8_lossy(&shown));
        shown.extend_from_slice(&chunk[..count]);
    }

    let shown = String::from_utf8(shown).unwrap();

    while_open(&shown);
    child
        .stdin
        .take()
        .unwrap()
        .write_all(answer.as_bytes())
        .unwrap();

    let mut rest = Vec::new();

    stdout.read_to_end(&mut rest).unwrap();

    let mut output = child.wait_with_output().unwrap();

    output.stdout = rest;

    (shown, output)
}

/// Runs `command` with one terminal as stdin, stdout and stderr, `input` typed beforehand,
/// and returns its exit code, what it showed and its pid.
pub(crate) fn on_terminal(mut command: Command, input: &str) -> (Option<i32>, String, u32) {
    let pty = openpty(None, None).unwrap();
    let mut master = File::from(pty.master);

    master.write_all(input.as_bytes()).unwrap();
    command
        .stdin(pty.slave.try_clone().unwrap())
        .stdout(pty.slave.try_clone().unwrap())
        .stderr(pty.slave);

    let mut child = command.spawn().unwrap();
    let status = wait_child(&mut child);
    let mut shown = Vec::new();

    // The slave stays open here, since `command` holds it until this returns, and in other
    // tests' children that inherit it, so the master never reaches end of file.
    fcntl(&master, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
    let _ = master.read_to_end(&mut shown);

    (
        status.code(),
        String::from_utf8_lossy(&shown).replace("\r\n", "\n"),
        child.id(),
    )
}

pub(crate) fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}
