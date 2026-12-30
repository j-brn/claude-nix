use std::fs;
use std::path::Path;
use std::process::{Child, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde_json::{Value, json};
use test_support::{short_socket_dir, unique, wait_until};

use crate::fixture::{Server, TASK, ctl_in, result_line};

/// The unix sockets bound to `socket`: the listener and every connection to it, queued or taken.
fn unix_connections(socket: &Path) -> usize {
    let path = socket.to_str().unwrap();

    fs::read_to_string("/proc/net/unix")
        .unwrap()
        .lines()
        .filter(|line| line.ends_with(path))
        .count()
}

fn still_waiting(child: &mut Child) -> bool {
    thread::sleep(Duration::from_millis(300));

    child.try_wait().unwrap().is_none()
}

fn none_line(revision: u64, stage: &str) -> Value {
    json!({"task": TASK, "revision": revision, "stage": stage, "verdict": "none",
           "variant": null, "comment": "", "comments": []})
}

#[test]
fn an_undelivered_verdict_is_returned_by_a_later_wait() {
    let server = Server::start();

    server.stage_variants();
    server.publish();

    let reply = server.verdict(&json!({
        "revision": 1, "verdict": "feedback", "variant": "A", "comment": "closer",
        "comments": [{"file": "a/index.html", "text": "bigger"}, {"file": "old.png", "text": "keep"}],
    }));

    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(
        result_line(server.spawn_ctl("wait")),
        json!({"task": TASK, "revision": 1, "stage": "layout", "verdict": "feedback",
               "variant": "A", "comment": "closer", "comments": [
                   {"file": "a/index.html", "title": "Variant A", "text": "bigger"},
                   {"file": "old.png", "title": "Earlier palette", "text": "keep"}]})
    );

    let mut second = server.spawn_ctl("wait");

    server.await_waits(2);
    assert!(still_waiting(&mut second), "a delivered verdict came twice");
    assert!(server.ctl("finish").status.success());
    assert_eq!(result_line(second), none_line(1, "layout"));
}

#[test]
fn a_new_wait_answers_the_older_one_with_none() {
    let server = Server::start();

    server.stage_variants();
    server.publish();

    let older = server.spawn_ctl("wait");

    server.await_waits(1);

    let mut newer = server.spawn_ctl("wait");

    assert_eq!(result_line(older), none_line(1, "layout"));
    assert!(still_waiting(&mut newer));
    assert!(server.ctl("finish").status.success());
    assert_eq!(result_line(newer), none_line(1, "layout"));
}

#[test]
fn only_the_newest_wait_gets_the_verdict() {
    let server = Server::start();

    server.stage_variants();
    server.publish();

    let older = server.spawn_ctl("wait");

    server.await_waits(1);

    let newer = server.spawn_ctl("wait");

    server.await_waits(2);
    assert_eq!(result_line(older), none_line(1, "layout"));
    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "feedback", "comment": "tighter"}))
            .status,
        200
    );
    assert_eq!(
        result_line(newer),
        json!({"task": TASK, "revision": 1, "stage": "layout", "verdict": "feedback",
               "variant": null, "comment": "tighter", "comments": []})
    );
}

#[test]
fn status_reports_a_verdict_whether_or_not_a_wait_took_it() {
    let server = Server::start();
    let status = || result_line(server.spawn_ctl("status"));

    assert_eq!(status(), json!({"state": "gone"}));

    server.stage_variants();
    server.publish();

    for _ in 0..2 {
        assert_eq!(status(), json!({"state": "open", "revision": 1}));
    }

    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "approve", "variant": "B"}))
            .status,
        200
    );

    let before = [status(), status()];
    let result = result_line(server.spawn_ctl("wait"));
    let decided = json!({"state": "approve", "revision": 1, "result": result});

    assert_eq!(result["verdict"], "approve");
    assert_eq!(before, [decided.clone(), decided.clone()]);
    assert_eq!(status(), decided);

    server.stage_single();
    server.publish();
    assert_eq!(status(), json!({"state": "open", "revision": 2}));
}

#[test]
fn status_leaves_a_pending_wait_alone() {
    let server = Server::start();

    server.stage_variants();
    server.publish();

    let mut wait = server.spawn_ctl("wait");

    server.await_waits(1);
    assert_eq!(
        result_line(server.spawn_ctl("status")),
        json!({"state": "open", "revision": 1})
    );
    assert!(still_waiting(&mut wait));
    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "feedback"}))
            .status,
        200
    );
    assert_eq!(result_line(wait)["verdict"], "feedback");
}

#[test]
fn a_wait_across_a_publish_returns_the_newer_revision() {
    let server = Server::start();

    server.stage_single();
    server.publish();

    let mut wait = server.spawn_ctl("wait");

    server.await_waits(1);
    server.stage_variants();
    assert_eq!(server.publish(), 2);
    assert!(still_waiting(&mut wait));
    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "approve"}))
            .status,
        409
    );
    assert_eq!(
        server
            .verdict(&json!({"revision": 2, "verdict": "approve", "variant": "B"}))
            .status,
        200
    );
    assert_eq!(
        result_line(wait),
        json!({"task": TASK, "revision": 2, "stage": "layout", "verdict": "approve",
               "variant": "B", "comment": "", "comments": []})
    );
}

#[test]
fn a_verdict_on_a_superseded_revision_is_not_returned() {
    let server = Server::start();

    server.stage_single();
    server.publish();
    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "approve"}))
            .status,
        200
    );
    server.stage_single();
    server.publish();

    let mut wait = server.spawn_ctl("wait");

    server.await_waits(1);
    assert!(still_waiting(&mut wait));
    assert!(server.ctl("finish").status.success());
    assert_eq!(result_line(wait), none_line(2, "final"));
}

#[test]
fn finish_gives_pending_waits_none_and_ends_the_server() {
    let mut server = Server::start();
    let waits = [server.spawn_ctl("wait"), server.spawn_ctl("wait")];

    server.await_waits(2);

    let out = server.ctl("finish");

    assert!(out.status.success());
    assert!(out.stdout.is_empty());

    for wait in waits {
        assert_eq!(result_line(wait), none_line(0, ""));
    }

    assert!(server.wait().success());
    assert!(!server.data.join("ctl.sock").exists());
}

#[test]
fn two_finishes_at_once_both_succeed() {
    let mut server = Server::start();
    let socket = server.data.join("ctl.sock");
    let pid = Pid::from_raw(server.child.id() as i32);

    // Stopped, the server cannot end on the first finish before the second has connected.
    kill(pid, Signal::SIGSTOP).unwrap();

    let finishes = [server.spawn_ctl("finish"), server.spawn_ctl("finish")];

    assert!(
        wait_until(|| unix_connections(&socket) == 3, 10),
        "the finishes did not connect"
    );
    kill(pid, Signal::SIGCONT).unwrap();

    for finish in finishes {
        let out = finish.wait_with_output().unwrap();

        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    assert!(server.wait().success());
}

#[test]
fn sigterm_gives_pending_waits_none_and_exits_zero() {
    let mut server = Server::start();

    server.stage_single();
    server.publish();

    let wait = server.spawn_ctl("wait");

    server.await_waits(1);
    kill(Pid::from_raw(server.child.id() as i32), Signal::SIGTERM).unwrap();
    assert_eq!(result_line(wait), none_line(1, "final"));
    assert!(server.wait().success());
    assert!(!server.data.join("ctl.sock").exists());
}

#[test]
fn the_tcp_listener_has_no_control_routes() {
    let server = Server::start();

    server.stage_single();

    let frame = server.frame_host();

    for path in [
        "/__dr/publish",
        "/__dr/wait",
        "/__dr/finish",
        "/__dr/ctl",
        "/publish",
        "/wait",
        "/finish",
        "/ctl",
    ] {
        for method in ["GET", "POST"] {
            assert_eq!(
                server.request(method, path, &[], "publish").status,
                404,
                "{method} {path}"
            );
            assert_eq!(
                server
                    .request(
                        method,
                        path,
                        &[("Host", &frame), ("Sec-Fetch-Dest", "empty")],
                        "publish"
                    )
                    .status,
                404,
                "{method} {path}"
            );
        }
    }

    assert!(server.incoming().join("review.json").exists());
    assert_eq!(server.state()["current"], 0);
    assert!(server.data.join("ctl.sock").exists());
}

#[test]
fn ctl_without_a_server_exits_one() {
    let dir = short_socket_dir(Path::new(&unique("drs")));

    for op in ["publish", "wait", "status", "finish"] {
        let start = Instant::now();
        let out = ctl_in(&dir, op)
            .env("DR_CTL_WAIT_MS", "300")
            .output()
            .unwrap();

        assert!(start.elapsed() >= Duration::from_millis(300), "{op}");
        assert!(start.elapsed() < Duration::from_secs(5), "{op}");
        assert_eq!(out.status.code(), Some(1), "{op}");
        assert!(out.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("not reachable"),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ctl_waits_for_a_server_that_comes_up() {
    let dir = short_socket_dir(Path::new(&unique("drs")));
    let socket = dir.join("ctl.sock");
    let finish = ctl_in(&dir, "finish")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    thread::sleep(Duration::from_millis(500));

    let mut server = Server::start_with(&[("DR_SOCKET", socket.to_str().unwrap())]);
    let out = finish.wait_with_output().unwrap();

    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(server.wait().success());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_socket_comes_from_dr_socket() {
    let dir = short_socket_dir(Path::new(&unique("drs")));
    let socket = dir.join("other.sock");
    let server = Server::start_with(&[("DR_SOCKET", socket.to_str().unwrap())]);

    server.stage_single();
    assert!(!server.data.join("ctl.sock").exists());
    assert_eq!(
        ctl_in(&server.data, "publish")
            .env("DR_CTL_WAIT_MS", "0")
            .status()
            .unwrap()
            .code(),
        Some(1)
    );

    let out = ctl_in(&server.data, "publish")
        .env("DR_SOCKET", &socket)
        .output()
        .unwrap();

    assert!(out.status.success());
    assert_eq!(out.stdout, b"1\n");
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}
