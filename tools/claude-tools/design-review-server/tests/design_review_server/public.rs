//! The public form: both hosts below a path, for requests that a relay forwards.

use serde_json::{Value, json};
use test_support::{Reply, wait_until};

use crate::fixture::{FRAME, ID, Server, TOKEN, shell_csp};

const HOST: &str = "review.example";
const FRAME_HOST: &str = "frame.example";
const FORBIDDEN: &str = "Forbidden. Open the URL the session printed.";

fn start() -> Server {
    let server = Server::start_with(&[
        ("REVIEW_PUBLIC_HOST", HOST),
        ("REVIEW_PUBLIC_FRAME_HOST", FRAME_HOST),
    ]);

    server.stage_single();
    server.publish();
    server
}

fn frame_get(server: &Server, path: &str, dest: &str) -> Reply {
    server.get(
        path,
        &[
            ("Host", FRAME_HOST),
            ("Cookie", ""),
            ("Sec-Fetch-Dest", dest),
        ],
    )
}

#[test]
fn a_public_page_can_read_that_the_review_ended() {
    let mut server = start();
    let finish = server.spawn_ctl("finish");
    let path = format!("/{ID}/__dr/state");

    assert!(
        wait_until(
            || {
                let reply = server.get(&path, &[("Host", HOST)]);
                let state: Value = serde_json::from_str(&reply.body).unwrap();

                state["ending"] == true
            },
            10
        ),
        "the state never said that the review ends"
    );

    let out = finish.wait_with_output().unwrap();

    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(server.wait().success());
}

#[test]
fn the_shell_answers_below_the_id_with_the_public_policy() {
    let server = start();
    let csp = shell_csp(&format!("https://{FRAME_HOST}/{FRAME}/"));

    for (path, cookie, status) in [
        ("/", true, 200),
        ("/page.js", true, 200),
        ("/__dr/state", true, 200),
        ("/nothing", true, 404),
        ("/", false, 403),
        (&format!("/?t={TOKEN}") as &str, false, 200),
    ] {
        let mut headers = vec![("Host", HOST)];

        if !cookie {
            headers.push(("Cookie", ""));
        }

        let reply = server.get(&format!("/{ID}{path}"), &headers);

        assert_eq!(reply.status, status, "{path}");
        assert_eq!(reply.header("review-id"), Some(ID), "{path}");
        assert_eq!(
            reply.header("content-security-policy"),
            Some(csp.as_str()),
            "{path}"
        );
    }

    let reply = server.get(&format!("/{ID}/__dr/state"), &[("Host", HOST)]);
    let state: Value = serde_json::from_str(&reply.body).unwrap();

    assert_eq!(state["frame"], format!("https://{FRAME_HOST}/{FRAME}"));
}

#[test]
fn the_token_page_scopes_the_cookie_to_the_review() {
    let server = start();
    let reply = server.get(
        &format!("/{ID}/?t={TOKEN}"),
        &[("Host", HOST), ("Cookie", "")],
    );

    assert_eq!(
        reply.header("set-cookie"),
        Some(format!("dr={TOKEN}; HttpOnly; SameSite=Strict; Path=/{ID}/; Secure").as_str())
    );
}

#[test]
fn the_frame_answers_below_its_label_with_the_public_policy() {
    let server = start();
    let frame = format!("https://{FRAME_HOST}/{FRAME}/");
    let csp = format!(
        "default-src 'none'; script-src {frame} 'unsafe-inline'; style-src {frame} 'unsafe-inline'; img-src {frame} data: blob:; font-src {frame} data:; media-src {frame}; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'; frame-ancestors https://{HOST}; sandbox allow-scripts; webrtc 'block'"
    );

    for (path, dest, status) in [
        (format!("/{FRAME}/r/1/index.html"), "iframe", 200),
        (format!("/{FRAME}/r/1/shot.png"), "image", 200),
        (format!("/{FRAME}/r/1/index.html"), "document", 403),
        (format!("/{FRAME}/r/1/missing.html"), "iframe", 404),
        (format!("/{FRAME}/__dr/state"), "empty", 404),
        ("/r/1/index.html".into(), "iframe", 403),
        (format!("/{ID}/r/1/index.html"), "iframe", 403),
    ] {
        let reply = frame_get(&server, &path, dest);

        assert_eq!(reply.status, status, "{path}");
        assert_eq!(reply.header("review-id"), Some(ID), "{path}");
        assert_eq!(
            reply.header("content-security-policy"),
            Some(csp.as_str()),
            "{path}"
        );
        assert_eq!(reply.header("set-cookie"), None, "{path}");
    }
}

#[test]
fn a_missing_prefix_or_a_wrong_origin_is_forbidden() {
    let server = start();
    let own = format!("https://{HOST}");
    let body = json!({"revision": 1, "verdict": "approve"}).to_string();
    let post = |path: &str, origin: &str| {
        server.request(
            "POST",
            path,
            &[
                ("Host", HOST),
                ("Origin", origin),
                ("Sec-Fetch-Site", "same-origin"),
            ],
            &body,
        )
    };
    let verdict = format!("/{ID}/__dr/verdict");

    for (path, origin) in [
        ("/__dr/verdict", own.as_str()),
        ("/fedcba9876543210/__dr/verdict", &own),
        (&verdict, "http://review.example"),
        (&verdict, "https://frame.example"),
        (&verdict, "null"),
        (&verdict, &format!("http://{}", server.shell_host())),
    ] {
        let reply = post(path, origin);

        assert_eq!(reply.status, 403, "{path} {origin}");
        assert_eq!(reply.body, FORBIDDEN);
        assert_eq!(reply.header("review-id"), Some(ID));
    }

    assert_eq!(server.state()["revisions"][0]["verdict"], Value::Null);
    assert_eq!(post(&verdict, &own).status, 200);
}

#[test]
fn local_and_foreign_hosts_get_no_review_id() {
    let server = start();
    let public = format!("https://{HOST}");

    for path in ["/", "/nothing", "/__dr/state"] {
        assert_eq!(server.get(path, &[]).header("review-id"), None, "{path}");
    }

    let forbidden = server.get("/", &[("Origin", &public)]);

    assert_eq!(forbidden.status, 403);
    assert_eq!(forbidden.header("review-id"), None);
    assert_eq!(
        server
            .frame_get("/r/1/index.html", "iframe")
            .header("review-id"),
        None
    );
    assert_eq!(server.state()["frame"], server.frame_origin());

    for host in ["evil.example", "review.example:443"] {
        let reply = server.get(&format!("/{ID}/"), &[("Host", host)]);

        assert_eq!(reply.status, 403, "{host}");
        assert_eq!(reply.header("review-id"), None, "{host}");
    }
}

#[test]
fn without_public_hosts_the_public_form_is_refused() {
    let server = Server::start();

    for (host, path) in [
        (HOST, format!("/{ID}/?t={TOKEN}")),
        (HOST, format!("/{ID}/")),
        (FRAME_HOST, format!("/{FRAME}/r/1/index.html")),
    ] {
        let reply = server.get(&path, &[("Host", host), ("Sec-Fetch-Dest", "iframe")]);

        assert_eq!(reply.status, 403, "{path}");
        assert_eq!(reply.header("review-id"), None, "{path}");
        assert_eq!(reply.header("set-cookie"), None, "{path}");
    }
}
