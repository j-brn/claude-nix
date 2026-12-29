//! Who gets an answer: the token, the cookie and the `Host`, `Origin` and `Sec-Fetch-Site` headers.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use crate::fixture::{FRAME, ID, Server, TOKEN, shell_csp};

const OTHER_TOKEN: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
const FORBIDDEN: &str = "Forbidden. Open the URL the session printed.";

#[test]
fn no_token_is_forbidden() {
    let server = Server::start();
    let reply = server.get("/", &[("Cookie", "")]);

    assert_eq!(reply.status, 403);
    assert_eq!(reply.body, FORBIDDEN);
    assert_eq!(server.get("/?t=", &[("Cookie", "")]).status, 403);
    assert_eq!(
        server
            .get(&format!("/__dr/state?t={TOKEN}"), &[("Cookie", "")])
            .status,
        403
    );
    assert_eq!(
        server.get("/__dr/state", &[("Cookie", "other=1")]).status,
        403
    );
}

#[test]
fn wrong_token_is_forbidden() {
    let server = Server::start();
    let reply = server.get(&format!("/?t={OTHER_TOKEN}"), &[("Cookie", "")]);

    assert_eq!(reply.status, 403);
    assert_eq!(reply.header("set-cookie"), None);

    for query in [
        format!("/?t={TOKEN}0"),
        format!("/?t={TOKEN}&t={TOKEN}"),
        format!("/?t=%61{}", &TOKEN[1..]),
    ] {
        assert_eq!(server.get(&query, &[("Cookie", "")]).status, 403, "{query}");
    }

    for cookie in [
        format!("dr={OTHER_TOKEN}"),
        format!("dr={}", &TOKEN[1..]),
        format!("hr={TOKEN}"),
        "dr=".into(),
    ] {
        assert_eq!(server.get("/", &[("Cookie", &cookie)]).status, 403);
    }
}

#[test]
fn right_token_sets_the_cookie_and_answers_the_refresh_page() {
    let server = Server::start();

    for site in ["", "cross-site", "none"] {
        let reply = server.get(
            &format!("/?t={TOKEN}"),
            &[("Cookie", ""), ("Sec-Fetch-Site", site)],
        );

        assert_eq!(reply.status, 200, "{site}");
        assert_eq!(
            reply.header("set-cookie"),
            Some(format!("dr={TOKEN}; HttpOnly; SameSite=Strict; Path=/").as_str())
        );
        assert_eq!(reply.header("referrer-policy"), Some("no-referrer"));
        assert!(
            reply
                .body
                .contains(r#"<meta http-equiv="refresh" content="0;url=./">"#)
        );
    }

    assert_eq!(
        server
            .request("POST", &format!("/?t={TOKEN}"), &[], "{}")
            .status,
        403
    );
}

#[test]
fn the_cookie_opens_the_page_and_its_files() {
    let server = Server::start();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");

    for (path, file, content_type) in [
        ("/", "page.html", "text/html; charset=utf-8"),
        ("/page.css", "page.css", "text/css; charset=utf-8"),
        ("/page.js", "page.js", "text/javascript; charset=utf-8"),
    ] {
        let reply = server.get(path, &[]);

        assert_eq!(reply.status, 200, "{path}");
        assert_eq!(reply.header("content-type"), Some(content_type), "{path}");
        assert_eq!(reply.body, fs::read_to_string(src.join(file)).unwrap());
        assert_eq!(reply.header("referrer-policy"), Some("same-origin"));
    }
}

#[test]
fn other_methods_without_the_cookie_are_forbidden() {
    let server = Server::start();
    let host = server.shell_host();
    let csp = shell_csp(&server.frame_origin());

    for (method, path) in [
        ("BREW", "/__dr/state"),
        ("CONNECT", host.as_str()),
        ("OPTIONS", "*"),
        ("HEAD", "/"),
    ] {
        let reply = server.request(method, path, &[("Cookie", "")], "");
        let body = if method == "HEAD" { "" } else { FORBIDDEN };

        assert_eq!(reply.status, 403, "{method}");
        assert_eq!(reply.body, body, "{method}");
        assert_eq!(
            reply.header("content-security-policy"),
            Some(csp.as_str()),
            "{method}"
        );
        assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(reply.header("cache-control"), Some("no-store"));
    }
}

#[test]
fn the_host_comes_only_from_the_host_header() {
    let server = Server::start();

    server.stage_single();
    server.publish();

    let shell = server.shell_host();
    let frame = server.frame_host();

    for (own, path) in [(&shell, "/__dr/state"), (&frame, "/r/1/index.html")] {
        let forwarded = format!("host={own}");
        let reply = server.get(
            path,
            &[
                ("Host", "evil.example"),
                ("X-Forwarded-Host", own),
                ("Forwarded", &forwarded),
                ("Sec-Fetch-Dest", "iframe"),
            ],
        );

        assert_eq!(reply.status, 403, "{own}");
        assert_eq!(
            server
                .get(
                    &format!("http://{own}{path}"),
                    &[("Host", "evil.example"), ("Sec-Fetch-Dest", "iframe")]
                )
                .status,
            403,
            "{own}"
        );
    }

    assert_eq!(
        server.get("http://evil.example/__dr/state", &[]).status,
        200
    );
    assert_eq!(
        server
            .get(
                "http://evil.example/r/1/index.html",
                &[
                    ("Host", &frame),
                    ("Cookie", ""),
                    ("Sec-Fetch-Dest", "iframe")
                ]
            )
            .status,
        200
    );
}

#[test]
fn a_verdict_from_another_origin_or_site_is_forbidden() {
    let server = Server::start();

    server.stage_single();
    server.publish();

    let body = json!({"revision": 1, "verdict": "approve"}).to_string();
    let own = format!("http://{}", server.shell_host());
    let frame = server.frame_origin();
    let cases: [&[(&str, &str)]; 5] = [
        &[("Origin", "null")],
        &[("Origin", "null"), ("Sec-Fetch-Site", "cross-site")],
        &[("Origin", &frame), ("Sec-Fetch-Site", "same-origin")],
        &[("Origin", &own), ("Sec-Fetch-Site", "cross-site")],
        &[("Origin", &own), ("Sec-Fetch-Site", "same-site")],
    ];

    for headers in cases {
        let reply = server.request("POST", "/__dr/verdict", headers, &body);

        assert_eq!(reply.status, 403, "{headers:?}");
        assert_eq!(reply.body, FORBIDDEN);
    }

    assert_eq!(server.state()["revisions"][0]["verdict"], Value::Null);

    let reply = server.request(
        "POST",
        "/__dr/verdict",
        &[("Origin", &own), ("Sec-Fetch-Site", "same-origin")],
        &body,
    );

    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(
        server.state()["revisions"][0]["verdict"]["verdict"],
        "approve"
    );
}

#[test]
fn foreign_origin_is_forbidden() {
    let server = Server::start();
    let own = format!("http://{}", server.shell_host());

    for origin in [
        "http://evil.example",
        "null",
        &format!("https://{}", server.shell_host()),
        &server.frame_origin(),
    ] {
        assert_eq!(
            server.get("/", &[("Origin", origin)]).status,
            403,
            "{origin}"
        );
        assert_eq!(
            server
                .get(&format!("/?t={TOKEN}"), &[("Origin", origin)])
                .status,
            403
        );
    }

    assert_eq!(server.get("/__dr/state", &[("Origin", &own)]).status, 200);
}

#[test]
fn cross_site_fetch_is_forbidden() {
    let server = Server::start();

    for path in ["/", "/__dr/state", "/page.js"] {
        for site in ["cross-site", "same-site"] {
            assert_eq!(
                server.get(path, &[("Sec-Fetch-Site", site)]).status,
                403,
                "{path} {site}"
            );
        }
    }

    let body = json!({"revision": 0, "verdict": "approve"}).to_string();

    assert_eq!(
        server
            .request(
                "POST",
                "/__dr/verdict",
                &[("Sec-Fetch-Site", "same-site")],
                &body
            )
            .status,
        403
    );

    for site in ["same-origin", "none"] {
        assert_eq!(
            server
                .get("/__dr/state", &[("Sec-Fetch-Site", site)])
                .status,
            200
        );
    }
}

#[test]
fn foreign_host_is_forbidden() {
    let server = Server::start();

    server.stage_single();
    server.publish();

    let hosts = [
        "127.0.0.1:1".to_string(),
        "evil.example".into(),
        format!("{ID}.localhost"),
        format!("{FRAME}.localhost"),
        format!("x{ID}.localhost:1"),
        format!("x{FRAME}.localhost:1"),
        format!("{ID}.localhost.evil:1"),
        format!("{FRAME}.localhost:1x"),
        "1123456789abcdef.localhost:1".into(),
    ];

    for host in &hosts {
        for path in [
            format!("/?t={TOKEN}"),
            "/__dr/state".into(),
            "/r/1/index.html".into(),
        ] {
            let reply = server.get(&path, &[("Host", host), ("Sec-Fetch-Dest", "iframe")]);

            assert_eq!(reply.status, 403, "{host} {path}");
            assert_eq!(reply.body, FORBIDDEN);
            assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
            assert_eq!(reply.header("access-control-allow-origin"), None);
            assert_eq!(reply.header("x-dns-prefetch-control"), None);
        }
    }
}

#[test]
fn two_host_headers_are_forbidden() {
    let server = Server::start();

    server.stage_single();
    server.publish();

    let shell = server.shell_host();
    let frame = server.frame_host();

    for hosts in [
        [shell.as_str(), "evil.example"],
        ["evil.example", shell.as_str()],
        [shell.as_str(), shell.as_str()],
        [frame.as_str(), frame.as_str()],
        [shell.as_str(), frame.as_str()],
    ] {
        let headers = [
            ("Host", hosts[0]),
            ("Host", hosts[1]),
            ("Sec-Fetch-Dest", "iframe"),
        ];

        assert_eq!(server.get("/__dr/state", &headers).status, 403, "{hosts:?}");
        assert_eq!(
            server.get("/r/1/index.html", &headers).status,
            403,
            "{hosts:?}"
        );
    }
}
