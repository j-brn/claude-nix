use std::fs;
use std::sync::atomic::Ordering;

use test_support::wait_until;

use crate::fixture::{DIFF, DIFFIT, INDEX, Review};

#[test]
fn forwarding_keeps_large_bodies_and_drops_upgrades() {
    let review = Review::start(DIFFIT);
    let large = "a".repeat(3 << 20);

    assert_eq!(review.request("POST", "/large", &[], &large).status, 200);
    assert_eq!(review.upstream.last("/large").body.len(), large.len());
    assert_eq!(
        review
            .get(
                "/upgrade",
                &[("Connection", "Upgrade"), ("Upgrade", "websocket")]
            )
            .status,
        200
    );

    let seen = review.upstream.last("/upgrade");

    assert_eq!(seen.headers.get("connection"), None);
    assert_eq!(seen.headers.get("upgrade"), None);
}

#[test]
fn good_cookie_is_proxied_without_the_cookie_and_with_difits_host() {
    let review = Review::start(DIFFIT);
    let reply = review.request(
        "POST",
        "/echo?x=1",
        &[
            ("Connection", "x-secret, close"),
            ("X-Secret", "1"),
            ("X-Keep", "2"),
        ],
        "a=b",
    );

    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, "ok");

    let seen = review.upstream.last("/echo?x=1");

    assert_eq!(
        seen.headers["host"],
        format!("127.0.0.1:{}", review.upstream.port)
    );
    assert_eq!(seen.headers.get("cookie"), None);
    assert_eq!(seen.headers.get("x-secret"), None);
    assert_eq!(seen.headers["x-keep"], "2");
    assert_eq!(seen.body, "a=b");
    assert_eq!(seen.headers["content-length"], "3");
    assert_eq!(seen.headers.get("transfer-encoding"), None);
    assert_eq!(fs::read_to_string(review.dir.join("stdin")).unwrap(), DIFF);
}

#[test]
fn both_content_length_and_chunked_reach_difit_with_one_framing() {
    let review = Review::start(DIFFIT);
    let chunked = "3\r\nabc\r\n0\r\n\r\n";

    for headers in [
        [("Content-Length", "3"), ("Transfer-Encoding", "chunked")],
        [("Transfer-Encoding", "chunked"), ("Content-Length", "3")],
    ] {
        assert_eq!(
            review.request("POST", "/echo", &headers, chunked).status,
            200
        );

        let seen = review.upstream.last("/echo");

        assert_eq!(seen.body, "abc");
        assert_eq!(seen.headers.get("content-length"), None);
        assert_eq!(seen.headers["transfer-encoding"], "chunked");
    }
}

#[test]
fn the_page_gets_the_bar_and_the_bar_is_served() {
    let review = Review::start(DIFFIT);
    let reply = review.get(
        "/",
        &[
            ("Accept-Encoding", "gzip"),
            ("If-None-Match", "\"x\""),
            ("Range", "bytes=0-1"),
        ],
    );

    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body,
        INDEX.replace(
            "</head>",
            r#"<script src="/__hr/bar.js" defer></script></head>"#
        )
    );
    assert_eq!(
        reply.header("content-length"),
        Some(reply.body.len().to_string().as_str())
    );

    let seen = review.upstream.last("/");

    for name in ["accept-encoding", "if-none-match", "range"] {
        assert_eq!(seen.headers.get(name), None, "{name}");
    }

    let bar = review.get("/__hr/bar.js", &[]);

    assert_eq!(bar.status, 200);
    assert_eq!(
        bar.header("content-type"),
        Some("text/javascript; charset=utf-8")
    );
    assert_eq!(bar.body, include_str!("../../src/bar.js"));
    assert_eq!(review.get("/__hr/other", &[]).status, 404);
    assert_eq!(
        review.request("POST", "/__hr/bar.js", &[], "a=b").status,
        404
    );
    assert_eq!(review.request("HEAD", "/__hr/bar.js", &[], "").status, 404);
}

#[test]
fn an_event_stream_passes_through() {
    let review = Review::start(DIFFIT);
    let (conn, data) = review.heartbeat();

    assert!(data.contains("content-type: text/event-stream"), "{data}");
    assert!(
        !data.to_ascii_lowercase().contains("access-control-"),
        "{data}"
    );
    assert!(data.contains("data: connected\n\n"), "{data}");

    let (head, _) = data.split_once("\r\n\r\n").unwrap();

    assert!(head.contains("\r\ntransfer-encoding: chunked"), "{head}");
    assert!(!head.contains("content-length"), "{head}");
    assert_eq!(review.upstream.streams.load(Ordering::SeqCst), 1);

    drop(conn);

    assert!(
        wait_until(|| review.upstream.streams.load(Ordering::SeqCst) == 0, 5),
        "the upstream stream outlived the client"
    );
}
