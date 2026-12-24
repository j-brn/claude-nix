use std::io::{Read, Write};
use std::net::Shutdown;
use std::thread;
use std::time::{Duration, Instant};

use nix::sys::signal::Signal;
use serde_json::{Value, json};
use test_support::wait_until;

use crate::fixture::{DIFFIT, Review};

fn expected(verdict: &str) -> Value {
    json!({"verdict": verdict, "threads": [
        {"file": "src/a.rs", "side": "new", "line": 12, "snapshot": "let a = 1;", "comments": ["why?", "ok"]},
        {"file": "b.md", "side": "old", "line": {"start": 3, "end": 5}, "snapshot": null, "comments": ["drop"]},
    ]})
}

fn one_line(stdout: &str) -> Value {
    assert!(stdout.ends_with('\n'), "{stdout:?}");
    assert_eq!(stdout.matches('\n').count(), 1, "{stdout:?}");

    serde_json::from_str(stdout).unwrap()
}

#[test]
fn the_finish_reply_closes_the_connection() {
    let mut review = Review::start(DIFFIT);
    let mut conn = review.connect();
    let mut data = String::new();

    conn.write_all(
        review
            .raw_request("POST", "/__hr/finish", &[], "verdict=approve")
            .as_bytes(),
    )
    .unwrap();
    conn.read_to_string(&mut data).unwrap();

    let (head, _) = data.split_once("\r\n\r\n").unwrap();

    assert!(head.starts_with("HTTP/1.1 200 "), "{head}");
    assert!(head.contains("\r\nconnection: close"), "{head}");

    let (status, stdout) = review.wait();

    assert!(status.success());
    assert_eq!(one_line(&stdout), expected("approve"));
}

#[test]
fn finish_checks_the_origin_a_browser_sends() {
    let mut review = Review::start(DIFFIT);
    let own = format!("http://{}", review.host());

    for origin in ["null", "http://evil.example"] {
        let reply = review.request(
            "POST",
            "/__hr/finish",
            &[("Origin", origin), ("Sec-Fetch-Site", "same-origin")],
            "verdict=approve",
        );

        assert_eq!(reply.status, 403, "{origin}");
    }

    let reply = review.request(
        "POST",
        "/__hr/finish",
        &[
            ("Origin", &own),
            ("Sec-Fetch-Site", "same-origin"),
            ("Sec-Fetch-Mode", "navigate"),
        ],
        "verdict=feedback",
    );

    assert_eq!(reply.status, 200);

    let (status, stdout) = review.wait();

    assert!(status.success());
    assert_eq!(one_line(&stdout), expected("feedback"));
}

#[test]
fn finish_takes_only_a_post_with_one_valid_verdict() {
    let mut review = Review::start(DIFFIT);

    assert_eq!(review.get("/__hr/finish", &[]).status, 405);

    let reply = review.get("/__hr/finish", &[]);

    assert_eq!(reply.body, "method not allowed");
    assert_eq!(reply.header("allow"), None);

    for form in [
        "verdict=maybe",
        "verdict=approve&verdict=feedback",
        "verdict=Approve",
        "",
        "verdict=%61pprove",
    ] {
        assert_eq!(review.finish(form).status, 400, "{form}");
    }

    assert_eq!(
        review
            .finish(&format!("verdict=approve&x={}", "a".repeat(5000)))
            .status,
        413
    );
    assert_eq!(review.child.try_wait().unwrap(), None);

    review.signal(Signal::SIGTERM);

    let (status, stdout) = review.wait();

    assert!(status.success());
    assert_eq!(one_line(&stdout)["verdict"], "none");
}

#[test]
fn finish_writes_one_line_and_exits_zero_despite_open_streams() {
    let mut review = Review::start(DIFFIT);
    let (_stream, _) = review.heartbeat();
    let (first, second) = thread::scope(|s| {
        let first = s.spawn(|| review.finish("verdict=feedback"));
        let second = s.spawn(|| review.finish("verdict=approve"));

        (first.join().unwrap(), second.join().unwrap())
    });
    let mut statuses = [first.status, second.status];
    let (done, verdict) = if first.status == 200 {
        (first, "feedback")
    } else {
        (second, "approve")
    };

    statuses.sort_unstable();

    assert_eq!(statuses, [200, 409]);
    assert_eq!(done.body, include_str!("../../src/done.html"));

    let (status, stdout) = review.wait();

    assert!(status.success());
    assert_eq!(one_line(&stdout), expected(verdict));
}

#[test]
fn nothing_from_the_child_reaches_stdout() {
    let mut review = Review::start(DIFFIT);

    assert_eq!(review.finish("verdict=approve").status, 200);

    let (status, stdout) = review.wait();
    let stderr = review.stderr();

    assert!(status.success());
    assert_eq!(one_line(&stdout), expected("approve"));

    for marker in ["child-stdout", "child-stderr", "difit server started on"] {
        assert!(stderr.contains(marker), "{marker} in {stderr}");
    }
}

#[test]
fn sigterm_writes_the_line_with_verdict_none() {
    let mut review = Review::start(DIFFIT);
    let start = Instant::now();

    review.signal(Signal::SIGTERM);

    let (status, stdout) = review.wait();

    assert!(status.success());
    assert_eq!(one_line(&stdout), expected("none"));
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn sigterm_during_a_finish_writes_no_second_line() {
    let mut review = Review::start(DIFFIT);
    let mut first = review.connect();

    first
        .write_all(
            review
                .raw_request("POST", "/__hr/finish", &[], "verdict=feedback")
                .as_bytes(),
        )
        .unwrap();

    // A 409 shows the first finish holds FINISHING; its line waits out the beacon margin.
    assert!(
        wait_until(|| review.finish("verdict=approve").status == 409, 5),
        "the first finish never took the review"
    );
    review.signal(Signal::SIGTERM);

    let mut reply = String::new();

    first.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 200 "), "{reply}");

    let (status, stdout) = review.wait();

    assert!(status.success());
    assert_eq!(one_line(&stdout), expected("feedback"));
}

#[test]
fn a_finish_from_a_closed_tab_still_writes_the_line() {
    let mut review = Review::start(DIFFIT);
    let mut conn = review.connect();

    conn.write_all(
        review
            .raw_request("POST", "/__hr/finish", &[], "verdict=approve")
            .as_bytes(),
    )
    .unwrap();
    thread::sleep(Duration::from_millis(50));
    conn.shutdown(Shutdown::Both).unwrap();
    drop(conn);

    let (status, stdout) = review.wait();

    assert!(status.success());
    assert_eq!(one_line(&stdout), expected("approve"));
}
