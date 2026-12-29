use std::io::Write;

use crate::container::{Container, reply};
use crate::fixture::{FRAME_HOST, ID, LABEL, PUBLIC_HOST, Published};

/// What a container may try to send beside its content.
const RESPONSE_HEADERS: &str = "Content-Type: text/html\r\n\
    Cache-Control: no-store\r\n\
    Content-Security-Policy: default-src 'self'\r\n\
    Content-Security-Policy: img-src 'none'\r\n\
    Referrer-Policy: no-referrer\r\n\
    X-Content-Type-Options: nosniff\r\n\
    Set-Cookie: dr=1; HttpOnly; Path=/0123456789abcdef/; Secure\r\n\
    Set-Cookie: dr=2; Path=/\r\n\
    Set-Cookie: hr=3; Path=/0123456789abcdef/; Domain=example\r\n\
    Set-Cookie: _oauth2_proxy=4; Path=/0123456789abcdef/\r\n\
    Access-Control-Allow-Origin: *\r\n\
    X-DNS-Prefetch-Control: off\r\n\
    Service-Worker-Allowed: /\r\n\
    Clear-Site-Data: \"*\"\r\n\
    Location: https://elsewhere.example/\r\n\
    Refresh: 0;url=https://elsewhere.example/\r\n\
    X-Accel-Redirect: /internal\r\n\
    Strict-Transport-Security: max-age=1\r\n";

const REQUEST_HEADERS: [(&str, &str); 14] = [
    ("Host", "elsewhere.example"),
    ("Cookie", "_oauth2_proxy=s; dr=token; hr=other; x=y"),
    ("Authorization", "Bearer secret"),
    ("X-Forwarded-User", "user"),
    ("X-Forwarded-For", "192.0.2.1"),
    ("Forwarded", "for=192.0.2.1"),
    ("X-Real-IP", "192.0.2.1"),
    ("X-Auth-Request-Email", "user@example"),
    ("Upgrade", "websocket"),
    ("Keep-Alive", "timeout=5"),
    ("X-Named", "by Connection"),
    ("Connection", "close, x-named"),
    ("Origin", "https://review.example"),
    ("Sec-Fetch-Site", "same-origin"),
];

#[test]
fn a_page_is_reached_below_its_id() {
    let review = Published::new(Container::plain("the page"));
    let reply = review.shell("POST", "/a/b?t=1&u=%2F", &REQUEST_HEADERS, "the verdict");
    let seen = review.container.only();
    let names: Vec<&str> = seen.headers.keys().map(String::as_str).collect();

    assert_eq!((reply.status, reply.body.as_str()), (200, "the page"));
    assert_eq!(seen.line, format!("POST /{ID}/a/b?t=1&u=%2F HTTP/1.1"));
    assert_eq!(seen.body, "the verdict");
    assert_eq!(seen.headers["host"], PUBLIC_HOST);
    assert_eq!(seen.headers["cookie"], "dr=token; hr=other");
    assert_eq!(
        names,
        [
            "content-length",
            "cookie",
            "host",
            "origin",
            "sec-fetch-site"
        ]
    );
}

#[test]
fn a_frame_is_reached_below_its_label() {
    let review = Published::new(Container::plain("the frame"));
    let reply = review.frame("GET", "/x?y", &REQUEST_HEADERS);
    let seen = review.container.only();
    let names: Vec<&str> = seen.headers.keys().map(String::as_str).collect();

    assert_eq!((reply.status, reply.body.as_str()), (200, "the frame"));
    assert_eq!(seen.line, format!("GET /{LABEL}/x?y HTTP/1.1"));
    assert_eq!(seen.headers["host"], FRAME_HOST);
    assert_eq!(names, ["host", "origin", "sec-fetch-site"]);
}

#[test]
fn only_listed_response_headers_reach_the_browser() {
    let review = Published::new(Container::start(|_, conn| {
        reply(conn, RESPONSE_HEADERS, "x");
    }));
    let common = [
        ("cache-control", "no-store"),
        ("connection", "close"),
        ("content-length", "1"),
        ("content-type", "text/html"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
    ];
    let policies = "default-src 'self'\nimg-src 'none'";
    let sandbox =
        format!("{policies}\nsandbox allow-scripts; frame-ancestors https://{PUBLIC_HOST}");
    let cookie = format!("dr=1; HttpOnly; Path=/{ID}/; Secure");

    for (reply, own) in [
        (
            review.shell("GET", "/", &[], ""),
            vec![
                ("content-security-policy", policies),
                ("set-cookie", &cookie),
            ],
        ),
        (
            review.frame("GET", "/", &[]),
            vec![
                ("access-control-allow-origin", "*"),
                ("content-security-policy", &sandbox),
                ("x-dns-prefetch-control", "off"),
            ],
        ),
    ] {
        let mut headers = reply.headers;
        let expected = common.iter().chain(&own);

        headers.remove("date");
        assert_eq!(
            headers,
            expected
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect()
        );
    }
}

#[test]
fn requests_that_no_page_needs_are_refused() {
    let review = Published::new(Container::plain("x"));
    let worker = review.shell("GET", "/sw.js", &[("Service-Worker", "script")], "");
    let document = review.frame("GET", "/", &[("Sec-Fetch-Dest", "document")]);
    let post = review.frame("POST", "/", &[]);
    let sandbox = format!("sandbox allow-scripts; frame-ancestors https://{PUBLIC_HOST}");

    assert_eq!(worker.status, 403);
    assert_eq!(document.status, 403);
    assert_eq!(post.status, 405);
    assert_eq!(
        document.header("content-security-policy"),
        Some(sandbox.as_str())
    );
    assert!(review.container.seen().is_empty());
}

#[test]
fn only_a_registered_id_or_label_is_found() {
    let review = Published::new(Container::plain("x"));
    let upper = ID.to_uppercase();

    for path in [
        "/".to_owned(),
        "/fedcba9876543210/".to_owned(),
        format!("/{upper}/"),
        format!("/{ID}0/"),
        format!("//{ID}/"),
        format!("/{ID}%2f"),
        format!("/x/{ID}/"),
        format!("/{LABEL}/"),
        "/_tunnel/0123456789abcdef".to_owned(),
    ] {
        assert_eq!(
            review.relay.shell.request("GET", &path, &[], "").status,
            404,
            "{path}"
        );
    }

    for path in [format!("/{ID}/"), format!("/{}/", &LABEL[1..])] {
        assert_eq!(
            review.relay.frame.request("GET", &path, &[], "").status,
            404,
            "{path}"
        );
    }

    assert!(review.container.seen().is_empty());
}

#[test]
fn a_page_without_its_slash_is_redirected() {
    let review = Published::new(Container::plain("x"));

    for (query, location) in [
        ("", format!("/{ID}/")),
        ("?t=a&b=%2F", format!("/{ID}/?t=a&b=%2F")),
    ] {
        let reply = review.shell("GET", query, &[], "");

        assert_eq!(reply.status, 307);
        assert_eq!(reply.header("location"), Some(location.as_str()));
    }

    let unknown = review
        .relay
        .shell
        .request("GET", "/fedcba9876543210", &[], "");

    assert_eq!(unknown.status, 404);
    assert!(review.container.seen().is_empty());
}

#[test]
fn a_response_that_is_not_the_reviews_is_withheld() {
    let ok = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n";
    let own = format!("Review-Id: {ID}\r\n");
    let answers = [
        format!("{ok}\r\nsecret"),
        format!("{ok}Review-Id: fedcba9876543210\r\n\r\nsecret"),
        format!("{ok}{own}{own}\r\nsecret"),
        format!(
            "HTTP/1.1 101 Switching Protocols\r\n{own}Connection: upgrade\r\nUpgrade: websocket\r\n\r\nsecret"
        ),
        "secret".to_owned(),
        String::new(),
    ];
    let count = answers.len();
    let review = Published::new(Container::start(move |request, conn| {
        let index: usize = request.headers["x-answer"].parse().unwrap();

        conn.write_all(answers[index].as_bytes()).unwrap();
    }));

    for index in 0..count {
        let index = index.to_string();
        let headers = [("X-Answer", index.as_str())];

        for reply in [
            review.shell("GET", "/", &headers, ""),
            review.frame("GET", "/", &headers),
        ] {
            assert_eq!(reply.status, 502, "{index}");
            assert!(!reply.body.contains("secret"), "{index}");
        }
    }
}

#[test]
fn nothing_secret_is_logged() {
    let review = Published::new(Container::start(|_, conn| {
        conn.write_all(b"HTTP/1.1 200 OK\r\nSet-Cookie: dr=cookie-value\r\n\r\n")
            .unwrap();
    }));
    let headers = [("Cookie", "dr=cookie-value")];

    assert_eq!(
        review.shell("GET", "/?t=query-value", &headers, "").status,
        502
    );
    assert_eq!(review.frame("GET", "/?t=query-value", &headers).status, 502);

    for log in [review.relay.stderr.text(), review.host.stderr.text()] {
        for secret in ["query-value", "cookie-value", LABEL, "token-of"] {
            assert!(!log.contains(secret), "{log}");
        }
    }
}
