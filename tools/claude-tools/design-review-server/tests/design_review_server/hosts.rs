//! What the shell host and the frame host serve, and the headers they send with it.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::fixture::{MOCKUP, Server, TOKEN, shell_csp};

const HTML: &str = "text/html; charset=utf-8";
const TEXT: &str = "text/plain; charset=utf-8";
const NOTICE_TITLE: &str = "<title>Not part of this review</title>";
const HELPER: &str = include_str!("../../src/helper.js");

fn frame_csp(frame: &str, shell: &str) -> String {
    format!(
        "default-src 'none'; script-src {frame} 'unsafe-inline'; style-src {frame} 'unsafe-inline'; img-src {frame} data: blob:; font-src {frame} data:; media-src {frame}; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'; frame-ancestors {shell}; sandbox allow-scripts; webrtc 'block'"
    )
}

/// `html` as the frame host serves it, with the helper script appended.
fn with_helper(html: &str) -> String {
    format!("{html}\n<script>{HELPER}</script>\n")
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hostile")
}

#[test]
fn the_frame_host_never_serves_the_shell() {
    let server = Server::start();

    server.stage_single();
    server.publish();

    let frame = server.frame_host();
    let cookie = format!("dr={TOKEN}");

    for path in [
        "/".to_string(),
        format!("/?t={TOKEN}"),
        "/page.js".into(),
        "/page.css".into(),
        "/__dr/state".into(),
        "/__dr/verdict".into(),
    ] {
        for dest in ["iframe", "empty", "script"] {
            let reply = server.get(
                &path,
                &[
                    ("Host", &frame),
                    ("Cookie", &cookie),
                    ("Sec-Fetch-Dest", dest),
                ],
            );

            assert_eq!(reply.status, 404, "{path} {dest}");
            assert_eq!(reply.header("set-cookie"), None);

            if dest == "iframe" {
                let target = path.split('?').next().unwrap();

                assert_eq!(reply.header("content-type"), Some(HTML), "{path}");
                assert!(
                    reply.body.contains(&format!("<code>{target}</code>")),
                    "{path}"
                );
                assert!(!reply.body.contains("dr-main"), "{path}");
                assert!(!reply.body.contains("src=\"/page.js\""), "{path}");
                assert!(!reply.body.contains(TOKEN), "{path}");
            } else {
                assert_eq!(reply.body, "not found", "{path} {dest}");
            }
        }
    }

    let body = json!({"revision": 1, "verdict": "approve"}).to_string();
    let reply = server.request(
        "POST",
        "/__dr/verdict",
        &[("Host", &frame), ("Sec-Fetch-Dest", "empty")],
        &body,
    );

    assert_eq!(reply.status, 404);
    assert_eq!(server.state()["revisions"][0]["verdict"], Value::Null);
}

#[test]
fn the_shell_host_never_serves_files() {
    let server = Server::start();

    server.stage_single();
    server.publish();

    for path in [
        "/r/1/index.html",
        "/r/1/shot.png",
        "/r/1/review.json",
        "/index.html",
    ] {
        for dest in ["iframe", "image", "document"] {
            assert_eq!(
                server.get(path, &[("Sec-Fetch-Dest", dest)]).status,
                404,
                "{path} {dest}"
            );
        }
    }
}

#[test]
fn shell_responses_carry_the_shell_policy() {
    let server = Server::start();
    let csp = shell_csp(&server.frame_origin());

    for (path, cookie, status) in [
        ("/", "", 403),
        ("/", "dr=x", 403),
        ("/", "default", 200),
        ("/__dr/state", "default", 200),
        ("/nothing", "default", 404),
        (&format!("/?t={TOKEN}") as &str, "", 200),
    ] {
        let headers: &[(&str, &str)] = if cookie == "default" {
            &[]
        } else {
            &[("Cookie", cookie)]
        };
        let reply = server.get(path, headers);

        assert_eq!(reply.status, status, "{path}");
        assert_eq!(
            reply.header("content-security-policy"),
            Some(csp.as_str()),
            "{path}"
        );
        assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(reply.header("cache-control"), Some("no-store"));
        assert_eq!(reply.header("access-control-allow-origin"), None);
        assert_eq!(reply.header("x-dns-prefetch-control"), None);
    }
}

#[test]
fn frame_responses_carry_the_frame_policy_and_cors() {
    let server = Server::start();

    server.stage_single();
    server.publish();

    let csp = frame_csp(
        &server.frame_origin(),
        &format!("http://{}", server.shell_host()),
    );

    for (path, dest, status, content_type) in [
        ("/r/1/index.html", "iframe", 200, HTML),
        ("/r/1/shot.png", "image", 200, "image/png"),
        ("/r/1/index.html", "", 403, TEXT),
        ("/r/1/missing.html", "iframe", 404, HTML),
        ("/__dr/state", "empty", 404, TEXT),
    ] {
        let reply = server.frame_get(path, dest);

        assert_eq!(reply.status, status, "{path}");
        assert_eq!(reply.header("content-type"), Some(content_type), "{path}");
        assert_eq!(
            reply.header("content-security-policy"),
            Some(csp.as_str()),
            "{path}"
        );
        assert_eq!(reply.header("access-control-allow-origin"), Some("*"));
        assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(reply.header("cache-control"), Some("no-store"));
        assert_eq!(reply.header("referrer-policy"), Some("no-referrer"));
        assert_eq!(reply.header("x-dns-prefetch-control"), Some("off"));
        assert_eq!(reply.header("set-cookie"), None);
    }

    let notice = server.frame_get("/r/1/missing.html", "iframe").body;

    assert!(notice.contains(NOTICE_TITLE), "{notice}");
    assert!(
        notice.contains("<code>/r/1/missing.html</code>"),
        "{notice}"
    );
    assert_eq!(server.frame_get("/__dr/state", "empty").body, "not found");
}

#[test]
fn a_missing_link_target_gets_the_notice_only_in_a_frame() {
    let server = Server::start();

    server.stage_single();
    server.publish();

    let frame = server.frame_host();
    let csp = frame_csp(
        &server.frame_origin(),
        &format!("http://{}", server.shell_host()),
    );
    let base = [("Host", frame.as_str()), ("Cookie", "")];
    let others: [&[(&str, &str)]; 4] = [
        &[base[0], base[1], ("Sec-Fetch-Dest", "document")],
        &base,
        &[
            base[0],
            base[1],
            ("Sec-Fetch-Dest", "iframe"),
            ("Sec-Fetch-Dest", "iframe"),
        ],
        &[base[0], base[1], ("Sec-Fetch-Dest", "image")],
    ];

    for (path, other) in [
        ("/pricing", (404, "not found")),
        ("/r/1/missing.html", (403, "Forbidden.")),
        ("/r/9/index.html", (403, "Forbidden.")),
        ("/r/1/x.txt", (404, "not found")),
    ] {
        let reply = server.frame_get(path, "iframe");

        assert_eq!(reply.status, 404, "{path}");
        assert_eq!(reply.header("content-type"), Some(HTML), "{path}");
        assert!(reply.body.starts_with("<!doctype html>"), "{path}");
        assert!(reply.body.contains(NOTICE_TITLE), "{path}");
        assert!(
            reply.body.contains(&format!("<code>{path}</code>")),
            "{path}"
        );
        assert_eq!(
            reply.header("content-security-policy"),
            Some(csp.as_str()),
            "{path}"
        );
        assert_eq!(reply.header("access-control-allow-origin"), Some("*"));
        assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(reply.header("cache-control"), Some("no-store"));
        assert_eq!(reply.header("referrer-policy"), Some("no-referrer"));
        assert_eq!(reply.header("x-dns-prefetch-control"), Some("off"));
        assert_eq!(reply.header("set-cookie"), None);

        for headers in others {
            let reply = server.get(path, headers);

            assert_eq!(
                (reply.status, reply.body.as_str()),
                other,
                "{path} {headers:?}"
            );
            assert_eq!(
                reply.header("content-type"),
                Some(TEXT),
                "{path} {headers:?}"
            );
        }
    }

    for path in ["/pricing", "/r/1/missing.html"] {
        let reply = server.request(
            "POST",
            path,
            &[base[0], base[1], ("Sec-Fetch-Dest", "iframe")],
            "",
        );

        assert_eq!(
            (reply.status, reply.body.as_str()),
            (404, "not found"),
            "{path}"
        );
    }
}

#[test]
fn the_notice_escapes_and_caps_the_target() {
    let server = Server::start();

    server.stage_single();
    server.publish();

    let notice = |path: &str| {
        let reply = server.frame_get(path, "iframe");

        assert_eq!(reply.status, 404, "{path}");
        assert!(reply.body.contains(NOTICE_TITLE), "{path}");

        let (_, rest) = reply.body.split_once("<code>").unwrap();

        rest.split_once("</code>").unwrap().0.to_string()
    };

    // hyper refuses a raw `<` or `>` in the request target before the frame host sees it.
    let raw = server.frame_get("/r/1/<b>&\"'.html", "iframe");

    assert_eq!(raw.status, 400);
    assert!(!raw.body.contains("<b>"), "{}", raw.body);
    assert_eq!(
        notice("/r/1/%3Cb%3E&\"'.html"),
        "/r/1/%3Cb%3E&amp;&quot;&#39;.html"
    );

    let odd = server.frame_get("/r/1/a\u{202E}b\u{00E9}.html", "iframe");

    assert_eq!(odd.status, 404);
    assert!(!odd.body.contains('\u{202E}'), "{}", odd.body);
    assert!(!odd.body.contains('\u{00E9}'), "{}", odd.body);
    assert!(odd.body.contains("a\u{FFFD}b\u{FFFD}.html"), "{}", odd.body);

    let long = format!("/{}", "&".repeat(1999));

    assert_eq!(notice(&long), format!("/{}…", "&amp;".repeat(199)));

    let exact = format!("/{}", "a".repeat(199));

    assert_eq!(notice(&exact), exact);

    let reply = server.frame_get(&format!("/r/1/missing.html?t={TOKEN}"), "iframe");

    assert_eq!(reply.status, 404);
    assert!(!reply.body.contains(TOKEN), "{}", reply.body);
    assert!(!reply.body.contains("?t="), "{}", reply.body);
}

#[test]
fn the_403_cases_keep_their_answer() {
    let server = Server::start();

    server.stage_single();
    server.stage(&[("top.svg", "<svg/>")]);
    server.publish();

    for (path, dest) in [
        ("/r/1/top.svg", "iframe"),
        ("/r/1/missing.svg", "iframe"),
        ("/r/1/missing.html", "document"),
    ] {
        let reply = server.frame_get(path, dest);

        assert_eq!(
            (reply.status, reply.body.as_str()),
            (403, "Forbidden."),
            "{path} {dest}"
        );
        assert_eq!(reply.header("content-type"), Some(TEXT), "{path} {dest}");
    }
}

#[test]
fn sec_fetch_dest_decides_what_a_file_may_be_loaded_as() {
    let server = Server::start();

    server.stage_single();
    server.stage(&[("top.svg", "<svg/>"), ("style.css", "p{}")]);
    server.publish();

    for (path, allowed, refused) in [
        (
            "/r/1/index.html",
            &["iframe"][..],
            &["", "document", "image", "frame", "embed", "object", "empty"][..],
        ),
        (
            "/r/1/top.svg",
            &["image"],
            &["", "document", "iframe", "embed", "object", "empty"],
        ),
        ("/r/1/style.css", &["style", "empty"], &["", "document"]),
        ("/r/1/shot.png", &["image"], &["", "document"]),
    ] {
        for dest in allowed {
            assert_eq!(server.frame_get(path, dest).status, 200, "{path} {dest}");
        }

        for dest in refused {
            assert_eq!(server.frame_get(path, dest).status, 403, "{path} {dest:?}");
        }
    }

    let frame = server.frame_host();
    let twice = [
        ("Host", frame.as_str()),
        ("Cookie", ""),
        ("Sec-Fetch-Dest", "iframe"),
        ("Sec-Fetch-Dest", "iframe"),
    ];

    assert_eq!(server.get("/r/1/index.html", &twice).status, 403);

    let reply = server.frame_get("/r/1/index.html?theme=dark", "iframe");

    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(reply.body, with_helper(MOCKUP));
}

#[test]
fn only_html_of_a_revision_gets_the_helper() {
    let server = Server::start();
    let linked = "<!doctype html><p>linked</p>";

    server.stage_single();
    server.stage(&[
        ("top.svg", "<svg/>"),
        ("style.css", "p{}"),
        ("app.js", "go()"),
        ("pages/linked.html", linked),
    ]);
    server.publish();

    for (path, dest, body) in [
        ("/r/1/index.html", "iframe", with_helper(MOCKUP)),
        ("/r/1/index.html?theme=dark", "iframe", with_helper(MOCKUP)),
        ("/r/1/pages/linked.html", "iframe", with_helper(linked)),
        (
            "/r/1/pages/linked.html?theme=light",
            "iframe",
            with_helper(linked),
        ),
        ("/r/1/top.svg", "image", "<svg/>".into()),
        ("/r/1/style.css", "style", "p{}".into()),
        ("/r/1/app.js", "script", "go()".into()),
        ("/r/1/shot.png", "image", "png".into()),
        ("/r/1/index.html", "document", "Forbidden.".into()),
    ] {
        assert_eq!(server.frame_get(path, dest).body, body, "{path} {dest}");
    }

    let notice = server.frame_get("/r/1/missing.html", "iframe");

    assert_eq!(notice.status, 404);
    assert!(notice.body.contains(NOTICE_TITLE), "{}", notice.body);
    assert!(!notice.body.contains(HELPER), "{}", notice.body);
    assert_eq!(
        fs::read_to_string(server.data.join("r/1/index.html")).unwrap(),
        MOCKUP
    );
    assert!(HELPER.is_ascii());

    let lower = HELPER.to_ascii_lowercase();

    assert!(!lower.contains("</script"));
    assert!(!lower.contains("<!--"));
}

#[test]
fn symlinks_traversal_and_unknown_types_are_not_served() {
    let server = Server::start();

    server.stage_single();
    server.publish();

    let rev = server.data.join("r/1");

    symlink("index.html", rev.join("link.html")).unwrap();
    symlink(".", rev.join("linked")).unwrap();
    symlink(server.data.join("incoming"), rev.join("out")).unwrap();
    fs::write(server.incoming().join("x.html"), MOCKUP).unwrap();
    fs::write(rev.join("secret.txt"), "secret").unwrap();
    fs::write(rev.join(".hidden.html"), MOCKUP).unwrap();
    fs::write(rev.join("noext"), MOCKUP).unwrap();
    fs::create_dir(rev.join("dir.html")).unwrap();

    for path in [
        "/r/1/link.html",
        "/r/1/linked/index.html",
        "/r/1/out/x.html",
        "/r/1/../1/index.html",
        "/r/1/%2e%2e/1/index.html",
        "/r/1/./index.html",
        "/r/1//index.html",
        "/r/1/index.html/",
        "/r/1/sub%2Findex.html",
        "/r/1/secret.txt",
        "/r/1/.hidden.html",
        "/r/1/noext",
        "/r/1/dir.html",
        "/r/1/review.json",
        "/r/1/spec.md",
        "/r/2/index.html",
        "/r/x/index.html",
        "/r/+1/index.html",
        "/r/01/index.html",
        "/r/1x/index.html",
        "/r/1/",
        "/r/1",
        "/r/../incoming/x.html",
    ] {
        assert_eq!(server.frame_get(path, "iframe").status, 404, "{path}");
    }

    assert_eq!(server.frame_get("/r/1/index.html", "iframe").status, 200);
}

#[test]
fn the_page_has_no_markup_sinks() {
    let page = include_str!("../../src/page.js");

    for sink in [
        ["inner", "HTML"],
        ["insertAdjacent", "HTML"],
        ["outer", "HTML"],
        ["document.", "write"],
    ]
    .map(|parts| parts.concat())
    {
        assert!(!page.contains(&sink), "{sink}");
    }
}

#[test]
fn the_hostile_fixture_publishes_and_is_served_with_the_frame_headers() {
    let server = Server::start();

    for entry in fs::read_dir(fixture()).unwrap() {
        let entry = entry.unwrap();

        fs::copy(entry.path(), server.incoming().join(entry.file_name())).unwrap();
    }

    assert_eq!(server.publish(), 1);

    let state = server.state();
    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(fixture().join("review.json")).unwrap()).unwrap();

    assert_eq!(state["revisions"][0]["manifest"], manifest);
    assert_eq!(
        state["revisions"][0]["spec"],
        fs::read_to_string(fixture().join("spec.md")).unwrap()
    );

    let csp = frame_csp(
        &server.frame_origin(),
        &format!("http://{}", server.shell_host()),
    );
    let page = server.frame_get("/r/1/index.html?theme=dark", "iframe");

    assert_eq!(page.status, 200);
    assert_eq!(
        page.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        page.body,
        with_helper(&fs::read_to_string(fixture().join("index.html")).unwrap())
    );
    assert_eq!(page.header("content-security-policy"), Some(csp.as_str()));
    assert_eq!(page.header("access-control-allow-origin"), Some("*"));
    assert_eq!(page.header("x-content-type-options"), Some("nosniff"));

    let svg = server.frame_get("/r/1/top.svg", "image");

    assert_eq!(svg.status, 200);
    assert_eq!(svg.header("content-type"), Some("image/svg+xml"));
    assert_eq!(svg.header("content-security-policy"), Some(csp.as_str()));

    for dest in ["document", "iframe", ""] {
        assert_eq!(server.frame_get("/r/1/top.svg", dest).status, 403, "{dest}");
    }

    for file in ["meta.html", "link.html", "forge.html", "mimic.html"] {
        let reply = server.frame_get(&format!("/r/1/{file}"), "iframe");

        assert_eq!(reply.status, 200, "{file}");
        assert_eq!(reply.header("content-security-policy"), Some(csp.as_str()));
        assert_eq!(
            reply.body,
            with_helper(&fs::read_to_string(fixture().join(file)).unwrap())
        );
        assert_eq!(
            server.frame_get(&format!("/r/1/{file}"), "document").status,
            403
        );
    }
}
