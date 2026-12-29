use crate::fixture::{DIFFIT, ID, Review, TOKEN};

const OTHER_TOKEN: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
const CSP: &str = "default-src 'self'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

#[test]
fn no_token_is_forbidden() {
    let review = Review::start(DIFFIT);

    let reply = review.get("/", &[("Cookie", "")]);

    assert_eq!(reply.status, 403);
    assert_eq!(reply.body, "Forbidden. Open the URL the session printed.");
    assert_eq!(review.get("/?t=", &[("Cookie", "")]).status, 403);
    assert_eq!(
        review
            .get(&format!("/api/comments-json?t={TOKEN}"), &[("Cookie", "")])
            .status,
        403
    );
    assert_eq!(
        review
            .get("/api/comments-json", &[("Cookie", "other=1")])
            .status,
        403
    );
    assert!(review.upstream.seen.lock().unwrap().is_empty());
}

#[test]
fn wrong_token_is_forbidden() {
    let review = Review::start(DIFFIT);
    let reply = review.get(&format!("/?t={OTHER_TOKEN}"), &[("Cookie", "")]);

    assert_eq!(reply.status, 403);
    assert_eq!(reply.header("set-cookie"), None);
    assert_eq!(
        review
            .get(&format!("/?t={TOKEN}0"), &[("Cookie", "")])
            .status,
        403
    );
    assert_eq!(
        review
            .get(&format!("/?t={TOKEN}&t={TOKEN}"), &[("Cookie", "")])
            .status,
        403
    );

    for cookie in [
        format!("hr={OTHER_TOKEN}"),
        format!("hr={}", &TOKEN[1..]),
        "hr=".into(),
    ] {
        assert_eq!(review.get("/", &[("Cookie", &cookie)]).status, 403);
    }

    assert_eq!(
        review
            .get(&format!("/?t=%61{}", &TOKEN[1..]), &[("Cookie", "")])
            .status,
        403
    );
}

#[test]
fn other_methods_without_the_cookie_are_forbidden() {
    let review = Review::start(DIFFIT);
    let host = review.host();

    for (method, path) in [
        ("BREW", "/echo"),
        ("CONNECT", host.as_str()),
        ("OPTIONS", "*"),
        ("HEAD", "/echo"),
    ] {
        let reply = review.request(method, path, &[("Cookie", "")], "");
        let body = if method == "HEAD" {
            ""
        } else {
            "Forbidden. Open the URL the session printed."
        };

        assert_eq!(reply.status, 403, "{method}");
        assert_eq!(reply.body, body, "{method}");
        assert_eq!(
            reply.header("content-security-policy"),
            Some(CSP),
            "{method}"
        );
    }

    assert!(review.upstream.seen.lock().unwrap().is_empty());
}

#[test]
fn the_host_comes_only_from_the_host_header() {
    let review = Review::start(DIFFIT);
    let own = review.host();

    assert_eq!(
        review
            .get(
                "/echo",
                &[
                    ("Host", "evil.example"),
                    ("X-Forwarded-Host", &own),
                    ("Forwarded", &format!("host={own}")),
                ],
            )
            .status,
        403
    );
    assert_eq!(
        review
            .get(&format!("http://{own}/echo"), &[("Host", "evil.example")])
            .status,
        403
    );
    assert!(review.upstream.seen.lock().unwrap().is_empty());
    assert_eq!(review.get("http://evil.example/echo", &[]).status, 200);

    let seen = review.upstream.last("/echo");

    assert_eq!(seen.headers.get("content-length"), None);
    assert_eq!(seen.headers.get("transfer-encoding"), None);
}

#[test]
fn right_token_sets_the_cookie_and_answers_the_refresh_page() {
    let review = Review::start(DIFFIT);

    for site in ["", "cross-site", "none"] {
        let reply = review.get(
            &format!("/?t={TOKEN}"),
            &[("Cookie", ""), ("Sec-Fetch-Site", site)],
        );

        assert_eq!(reply.status, 200, "{site}");
        assert_eq!(
            reply.header("set-cookie"),
            Some(format!("hr={TOKEN}; HttpOnly; SameSite=Strict; Path=/").as_str())
        );
        assert!(
            reply
                .body
                .contains(r#"<meta http-equiv="refresh" content="0;url=./">"#)
        );
    }

    assert_eq!(
        review
            .request("POST", &format!("/?t={TOKEN}"), &[], "a=b")
            .status,
        403
    );
}

#[test]
fn foreign_origin_is_forbidden() {
    let review = Review::start(DIFFIT);
    let own = format!("http://{}", review.host());

    for origin in [
        "http://evil.example",
        "null",
        &format!("https://{}", review.host()),
    ] {
        assert_eq!(
            review.get("/", &[("Origin", origin)]).status,
            403,
            "{origin}"
        );
        assert_eq!(
            review
                .get(&format!("/?t={TOKEN}"), &[("Origin", origin)])
                .status,
            403
        );
    }

    assert_eq!(review.get("/echo", &[("Origin", &own)]).status, 200);
}

#[test]
fn cross_site_fetch_is_forbidden_on_every_other_path() {
    let review = Review::start(DIFFIT);

    for path in ["/", "/api/comments-json", "/__hr/bar.js", "/__hr/finish"] {
        for site in ["cross-site", "same-site"] {
            assert_eq!(
                review.get(path, &[("Sec-Fetch-Site", site)]).status,
                403,
                "{path}"
            );
        }
    }

    for site in ["same-origin", "none"] {
        assert_eq!(review.get("/echo", &[("Sec-Fetch-Site", site)]).status, 200);
    }

    assert!(
        review
            .upstream
            .seen
            .lock()
            .unwrap()
            .iter()
            .all(|s| s.path == "/echo")
    );
}

#[test]
fn foreign_host_is_forbidden() {
    let review = Review::start(DIFFIT);
    let hosts = [
        "127.0.0.1:1".to_string(),
        "evil.example".into(),
        format!("{ID}.localhost"),
        format!("x{ID}.localhost:1"),
        format!("{ID}.localhost.evil:1"),
        format!("{ID}.localhost:1x"),
        "fedcba9876543210.localhost:1".into(),
    ];

    for host in &hosts {
        assert_eq!(
            review
                .get(&format!("/?t={TOKEN}"), &[("Host", host)])
                .status,
            403,
            "{host}"
        );
        assert_eq!(review.get("/echo", &[("Host", host)]).status, 403, "{host}");
    }

    assert!(review.upstream.seen.lock().unwrap().is_empty());
}

#[test]
fn every_response_carries_the_policy_and_no_cors_headers() {
    let review = Review::start(DIFFIT);
    let replies = [
        review.get("/", &[("Cookie", "")]),
        review.get(&format!("/?t={TOKEN}"), &[]),
        review.get("/", &[]),
        review.get("/echo", &[]),
        review.get("/__hr/bar.js", &[]),
        review.get("/policy", &[]),
    ];

    for (i, reply) in replies.iter().enumerate() {
        let referrer = if i == 1 { "no-referrer" } else { "same-origin" };

        assert_eq!(reply.header("content-security-policy"), Some(CSP), "{i}");
        assert_eq!(reply.header("referrer-policy"), Some(referrer), "{i}");
        assert!(
            reply
                .headers
                .keys()
                .all(|k| !k.starts_with("access-control-")),
            "{:?}",
            reply.headers
        );
    }
}

#[test]
fn no_response_is_stored_or_sniffed() {
    let review = Review::start(DIFFIT);

    for (reply, status) in [
        (review.get("/", &[("Cookie", "")]), 403),
        (review.get(&format!("/?t={TOKEN}"), &[]), 200),
        (review.get("/", &[]), 200),
        (review.get("/policy", &[]), 200),
        (review.get("/__hr/bar.js", &[]), 200),
        (review.get("/__hr/other", &[]), 404),
        (review.get("/__hr/finish", &[]), 405),
    ] {
        assert_eq!(reply.status, status);
        assert_eq!(reply.header("cache-control"), Some("no-store"), "{status}");
        assert_eq!(
            reply.header("x-content-type-options"),
            Some("nosniff"),
            "{status}"
        );
    }
}

#[test]
fn two_host_headers_are_forbidden() {
    let review = Review::start(DIFFIT);
    let own = review.host();

    for hosts in [
        [own.as_str(), "evil.example"],
        ["evil.example", own.as_str()],
        [own.as_str(), own.as_str()],
    ] {
        let headers = [("Host", hosts[0]), ("Host", hosts[1])];

        assert_eq!(review.get("/echo", &headers).status, 403, "{hosts:?}");
    }

    assert!(review.upstream.seen.lock().unwrap().is_empty());
}
