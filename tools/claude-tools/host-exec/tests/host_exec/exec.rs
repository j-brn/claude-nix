use std::io::{BufRead, BufReader};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, ExitStatus, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};
use std::{fs, thread};

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use test_support::{bash, wait_until};

use crate::fixture::{Broker, PROMPT_TIMEOUT, REASON, UNIT, next_frame, request, run, text};

fn wait_child(child: &mut Child, seconds: u64) -> ExitStatus {
    let mut status = None;

    assert!(wait_until(
        || {
            status = child.try_wait().unwrap();
            status.is_some()
        },
        seconds
    ));

    status.unwrap()
}

fn reaped(pid: i32) -> bool {
    !Path::new(&format!("/proc/{pid}")).exists()
}

// The broker keeps the command's zombie until it has signalled the group, and
// killpg still finds zombies, so only live members count.
fn group_gone(pgid: i32) -> bool {
    let pgid = pgid.to_string();

    fs::read_dir("/proc").unwrap().flatten().all(|entry| {
        let stat = fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
        let fields: Vec<&str> = stat
            .rsplit_once(") ")
            .map_or_else(Vec::new, |(_, rest)| rest.split(' ').collect());

        !matches!(fields.as_slice(), [state, _, group, ..] if *group == pgid && !matches!(*state, "Z" | "X"))
    })
}

#[test]
fn client_gone_during_prompt_does_not_run() {
    let b = Broker::start();

    b.zenity.hold_prompt();
    let conn = b.connect(&request("touch gone", &b.root()));

    assert!(b.zenity.entered());
    // A concurrent spawn may still hold a copy of the fd between fork and exec.
    conn.shutdown(std::net::Shutdown::Both).unwrap();
    drop(conn);
    b.zenity.set("release", "");
    assert!(wait_until(|| !b.log.lines().is_empty(), 5));
    assert_eq!(
        b.log.lines(),
        [format!(
            "{UNIT} gone cwd=\"{}\" cmd=\"touch gone\" reason=\"{REASON}\"",
            b.root()
        )]
    );
    assert!(!b.root.join("gone").exists());
}

#[test]
fn disconnect_kills_process_group() {
    let b = Broker::start();
    let mut reader = BufReader::new(b.connect(&request("echo $$; sleep 60", &b.root())));
    let (tag, payload) = next_frame(&mut reader).unwrap();
    let pgid: i32 = text(&payload).trim().parse().unwrap();

    assert_eq!(tag, b'o');
    assert!(!group_gone(pgid));
    drop(reader);
    let start = Instant::now();

    assert!(wait_until(|| group_gone(pgid), 5));
    assert!(start.elapsed() < Duration::from_secs(3));
    assert!(wait_until(|| reaped(pgid), 3));
    assert!(
        b.log
            .logged(&format!("{UNIT} killed cmd=\"echo $$; sleep 60\"")),
        "{:?}",
        b.log.lines()
    );
}

#[test]
fn closed_stdout_ends_client_and_command() {
    let b = Broker::start();
    let mut client = b
        .client("echo $$; exec yes")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = String::new();

    BufReader::new(client.stdout.take().unwrap())
        .read_line(&mut first)
        .unwrap();
    let pgid: i32 = first.trim().parse().unwrap();

    assert_eq!(
        wait_child(&mut client, 5).signal(),
        Some(Signal::SIGPIPE as i32)
    );
    assert!(wait_until(|| group_gone(pgid), 5));
}

#[test]
fn start_failure_reported() {
    let b = Broker::spawn(Path::new("/nonexistent/bash"), |_, _| {});
    let (code, out, err) = b.host_run("true");

    assert!(
        code == 125 && out.is_empty() && err.starts_with("host-run: could not start: "),
        "{err}"
    );
    assert!(
        b.log.last_log(&format!("{UNIT} exit 125 cmd=\"true\"")),
        "{:?}",
        b.log.lines()
    );
}

#[test]
fn background_child_does_not_hold_the_reply() {
    let b = Broker::start();
    let start = Instant::now();
    let (code, out, err) = b.host_run("sleep 60 & echo $$");
    let pgid: i32 = out.trim().parse().unwrap();

    assert_eq!((code, err.as_str()), (0, ""));
    assert!(start.elapsed() < Duration::from_secs(4));
    assert!(wait_until(|| group_gone(pgid), 5));
    assert!(wait_until(|| reaped(pgid), 3));
}

#[test]
fn leftover_stopped_while_client_holds_the_socket() {
    let b = Broker::start();
    let mut reader = BufReader::new(b.connect(&request("sleep 60 & echo $$", &b.root())));
    let (_, payload) = next_frame(&mut reader).unwrap();
    let pgid: i32 = text(&payload).trim().parse().unwrap();

    assert_eq!(next_frame(&mut reader).map(|(tag, _)| tag), Some(b'x'));
    assert!(wait_until(|| group_gone(pgid), 5));
    assert!(wait_until(|| reaped(pgid), 3));
    drop(reader);
}

#[test]
fn sigterm_ignored_gets_sigkill() {
    let b = Broker::start();
    let mut reader =
        BufReader::new(b.connect(&request("trap '' TERM; echo $$; sleep 60", &b.root())));
    let (_, payload) = next_frame(&mut reader).unwrap();
    let pgid: i32 = text(&payload).trim().parse().unwrap();
    let start = Instant::now();

    drop(reader);
    thread::sleep(Duration::from_secs(3));
    assert!(!group_gone(pgid), "SIGTERM alone stopped the group");
    assert!(wait_until(|| group_gone(pgid) && reaped(pgid), 10));
    assert!(
        start.elapsed() > Duration::from_secs(9),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn approved_command_sees_the_deadline_from_the_arrival_of_its_request() {
    let b = Broker::spawn(&bash(), |_, command| {
        command.env("CLAUDE_UNLOCK_UNTIL", "1");
    });
    let timeout: u64 = PROMPT_TIMEOUT.parse().unwrap();
    let deadline = || UNIX_EPOCH.elapsed().unwrap().as_secs() + timeout;

    b.zenity.hold_prompt();

    let earliest = deadline();
    let (latest, (_, out, _)) = thread::scope(|s| {
        let request = s.spawn(|| b.host_run("echo \"$CLAUDE_UNLOCK_UNTIL\""));

        assert!(b.zenity.entered());

        let latest = deadline();

        thread::sleep(Duration::from_secs(2));
        b.zenity.set("release", "");

        (latest, request.join().unwrap())
    });
    let until: u64 = out.trim_end().parse().unwrap();

    assert!(
        (earliest..=latest).contains(&until),
        "{until} not in {earliest}..={latest}"
    );
}

#[test]
fn signal_and_stdin() {
    let b = Broker::start();

    assert_eq!(b.host_run("kill -TERM $$"), run(143, "", ""));
    assert_eq!(b.host_run("kill -RTMIN $$"), run(162, "", ""));
    let start = Instant::now();

    assert_eq!(b.host_run("cat"), run(0, "", ""));
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[test]
fn shutdown_stops_commands_and_removes_socket() {
    let mut b = Broker::start();
    let mut reader = BufReader::new(b.connect(&request("echo $$; sleep 60", &b.root())));
    let (_, payload) = next_frame(&mut reader).unwrap();
    let pgid: i32 = text(&payload).trim().parse().unwrap();

    assert!(!group_gone(pgid));
    kill(Pid::from_raw(b.server.child.id() as i32), Signal::SIGTERM).unwrap();

    assert_eq!(wait_child(&mut b.server.child, 5).code(), Some(0));
    assert!(!b.sock.exists());
    assert!(wait_until(|| group_gone(pgid), 5));
}
