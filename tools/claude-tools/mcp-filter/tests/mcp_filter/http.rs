use std::net::{Ipv4Addr, TcpListener};

use serde_json::{Value, json};

use crate::fixture::{Filter, Fixture, Mode, assert_forwarded_headers, rpc_to};

fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn http_status_cases() {
    let f = Fixture::start();
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string();
    let length = ping.len().to_string();
    let ping = Some(ping.as_bytes());

    assert_eq!(f.request("POST", ping, &[], "/other").status, 404);
    assert_eq!(f.request("POST", ping, &[], "/stream?x=1").status, 404);
    assert_eq!(f.request("POST", ping, &[], "/stream?").status, 404);
    assert_eq!(f.request("POST", ping, &[], "/stream/").status, 404);

    for verb in ["GET", "PUT", "PATCH", "OPTIONS", "HEAD"] {
        assert_eq!(f.request(verb, None, &[], "/stream").status, 405, "{verb}");
    }

    let evil = format!("localhost.evil:{}", f.filter.port);

    for host in ["evil.example", "127.0.0.1", "127.0.0.1:1", &evil] {
        assert_eq!(
            f.request("POST", ping, &[("Host", host)], "/stream").status,
            403,
            "{host}"
        );
    }

    assert_eq!(
        f.request("POST", ping, &[("Content-Type", "text/plain")], "/stream")
            .status,
        415
    );

    let long = "x".repeat(129);

    for session in ["bad session", &long, "café"] {
        let response = f.request("POST", ping, &[("Mcp-Session-Id", session)], "/stream");

        assert_eq!(response.status, 400, "{session}");
    }

    assert!(f.upstream.is_untouched());

    let localhost = format!("localhost:{}", f.filter.port);

    assert_eq!(
        f.request("POST", ping, &[("Host", &localhost)], "/stream")
            .status,
        200
    );
    f.upstream.take_seen();

    let twice = [
        ("Content-Length", length.as_str()),
        ("Content-Length", &length),
    ];

    assert_eq!(f.request("POST", ping, &twice, "/stream").status, 200);
    f.upstream.take_seen();

    let too_long = ((1 << 20) + 1).to_string();
    let cases: [(&[(&str, &str)], u16); 7] = [
        (&[], 411),
        (&[("Content-Length", "abc")], 400),
        (&[("Content-Length", "-1")], 400),
        (
            &[("Content-Length", "5"), ("Transfer-Encoding", "chunked")],
            400,
        ),
        (
            &[
                ("Content-Length", "5"),
                ("Transfer-Encoding", "chunked"),
                ("Expect", "100-continue"),
            ],
            400,
        ),
        (&[("Content-Length", "5"), ("Content-Length", "6")], 400),
        (
            &[("Content-Length", &too_long), ("Expect", "100-continue")],
            413,
        ),
    ];

    for (headers, status) in cases {
        let response = f.request("POST", None, headers, "/stream");

        assert_eq!(response.status, status, "{headers:?}");
    }

    let absolute = format!("http://127.0.0.1:{}/stream", f.filter.port);

    assert_eq!(f.request("POST", ping, &[], &absolute).status, 404);

    let big = "x".repeat(65 << 10);
    let response = f.request("POST", ping, &[("X-Big", &big)], "/stream");

    assert!(response.status >= 400, "{}", response.status);
    assert!(f.upstream.is_untouched());
}

#[test]
fn upstream_failures() {
    let f = Fixture::start();

    for mode in [
        Mode::Garbage,
        Mode::Html,
        Mode::Oversize,
        Mode::SseNomatch,
        Mode::WrongId,
    ] {
        f.upstream.set_mode(mode);

        let (status, body) = f.rpc("ping", None);

        assert_eq!(status, 502, "{body}");
        assert_eq!(body["error"]["code"], -32603, "{body}");
    }

    for mode in [Mode::Expired, Mode::ExpiredText] {
        f.upstream.set_mode(mode);

        let response = f.post(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}), &[]);

        assert_eq!(response.status, 404);
        assert_eq!(response.body, Value::Null);
        assert!(!response.headers.contains_key("mcp-session-id"));
    }

    f.upstream.set_mode(Mode::RpcError);

    let (status, body) = f.rpc("ping", None);

    assert_eq!(status, 200);
    assert_eq!(
        body,
        json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32000, "message": "boom"}})
    );

    let down = Filter::spawn(free_port(), &f.root);
    let (status, body) = rpc_to(down.port, "ping", None);

    assert_eq!(status, 502);
    assert_eq!(body["error"]["code"], -32603);
}

#[test]
fn delete_forwards_session_only() {
    let f = Fixture::start();
    let response = f.request(
        "DELETE",
        None,
        &[
            ("Mcp-Session-Id", "client-session"),
            ("X-Project-Path", "/etc"),
        ],
        "/stream",
    );
    let seen = f.upstream.take_seen().remove(0);

    assert_eq!(response.status, 200);
    assert_eq!(seen.verb, "DELETE");
    assert_forwarded_headers(&seen);
    assert_eq!(seen.headers["mcp-session-id"], "client-session");
    assert_eq!(f.request("DELETE", None, &[], "/stream").status, 400);
    assert!(f.upstream.is_untouched());
}
