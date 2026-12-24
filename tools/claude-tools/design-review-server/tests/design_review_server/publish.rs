use std::fs;
use std::os::unix::fs::symlink;

use serde_json::{Value, json};

use crate::fixture::{MOCKUP, SINGLE, Server, TASK, VARIANTS};

#[test]
fn state_before_a_publish_is_empty() {
    let server = Server::start();

    assert_eq!(
        server.state(),
        json!({"task": TASK, "frame": server.frame_origin(), "current": 0, "revisions": []})
    );
}

#[test]
fn publish_bumps_the_revision() {
    let server = Server::start();

    server.stage_single();
    assert_eq!(server.publish(), 1);
    assert!(server.incoming_is_empty());
    assert_eq!(
        fs::read_to_string(server.data.join("r/1/index.html")).unwrap(),
        MOCKUP
    );

    server.stage_variants();
    assert_eq!(server.publish(), 2);

    let state = server.state();

    assert_eq!(state["current"], 2);
    assert_eq!(
        state["revisions"],
        json!([
            {"revision": 2, "manifest": serde_json::from_str::<Value>(VARIANTS).unwrap(),
             "spec": null, "verdict": null},
            {"revision": 1, "manifest": serde_json::from_str::<Value>(SINGLE).unwrap(),
             "spec": "# Spec\n", "verdict": null},
        ])
    );
}

#[test]
fn a_task_directory_with_extra_files_publishes() {
    let server = Server::start();

    server.stage_single();
    server.stage(&[
        ("notes.txt", "notes"),
        ("drafts/old.html", MOCKUP),
        ("fonts/a.woff2", "font"),
    ]);
    assert_eq!(server.publish(), 1);
    assert_eq!(
        fs::read_to_string(server.data.join("r/1/notes.txt")).unwrap(),
        "notes"
    );
    assert_eq!(
        server.frame_get("/r/1/drafts/old.html", "iframe").status,
        200
    );

    let font = server.frame_get("/r/1/fonts/a.woff2", "font");

    assert_eq!(font.status, 200);
    assert_eq!(font.header("content-type"), Some("font/woff2"));
    assert_eq!(server.frame_get("/r/1/notes.txt", "iframe").status, 404);
}

fn artifact_manifest(file: &str) -> String {
    format!(
        r#"{{"title":"t","stage":"s","artifacts":[{{"file":"{file}","stage":"s","title":"t"}}]}}"#
    )
}

/// Each manifest or its label, with the files staged for it.
fn refused_publishes() -> Vec<(String, Vec<(&'static str, &'static str)>)> {
    vec![
        ("no review.json".into(), vec![("index.html", MOCKUP)]),
        ("not json".into(), vec![("review.json", "{")]),
        (
            "no title".into(),
            vec![("review.json", r#"{"stage":"s","artifacts":[]}"#)],
        ),
        (
            "bad viewport".into(),
            vec![
                (
                    "review.json",
                    r#"{"title":"t","stage":"s","artifacts":[{"file":"a.html","stage":"s","title":"t","viewport":"tv"}]}"#,
                ),
                ("a.html", MOCKUP),
            ],
        ),
        (
            "bad theme".into(),
            vec![
                (
                    "review.json",
                    r#"{"title":"t","stage":"s","artifacts":[{"file":"a.html","stage":"s","title":"t","theme":"sepia"}]}"#,
                ),
                ("a.html", MOCKUP),
            ],
        ),
        (
            "bad group".into(),
            vec![
                (
                    "review.json",
                    r#"{"title":"t","stage":"s","artifacts":[{"file":"a.html","stage":"s","title":"t","group":1}]}"#,
                ),
                ("a.html", MOCKUP),
            ],
        ),
        (artifact_manifest("missing.html"), vec![]),
        (artifact_manifest("notes.txt"), vec![("notes.txt", "x")]),
        (artifact_manifest("../x.html"), vec![]),
        (
            artifact_manifest(".hidden.html"),
            vec![(".hidden.html", MOCKUP)],
        ),
        (artifact_manifest("a b.html"), vec![("a b.html", MOCKUP)]),
        (artifact_manifest("dir.html"), vec![("dir.html/x", MOCKUP)]),
        (
            "duplicate".into(),
            vec![
                (
                    "review.json",
                    r#"{"title":"t","stage":"s","artifacts":[{"file":"a.html","stage":"s","title":"t"},{"file":"a.html","stage":"s","title":"u"}]}"#,
                ),
                ("a.html", MOCKUP),
            ],
        ),
        (
            "missing spec".into(),
            vec![(
                "review.json",
                r#"{"title":"t","stage":"s","spec":"spec.md","artifacts":[]}"#,
            )],
        ),
        (
            "spec outside".into(),
            vec![(
                "review.json",
                r#"{"title":"t","stage":"s","spec":"../spec.md","artifacts":[]}"#,
            )],
        ),
    ]
}

#[test]
fn a_failed_publish_leaves_no_stale_files_and_uses_no_number() {
    let server = Server::start();
    let cases = refused_publishes();

    for (manifest, files) in &cases {
        if manifest.starts_with('{') {
            server.stage(&[("review.json", manifest)]);
        }
        server.stage(files);
        server.stage(&[("stray.html", MOCKUP)]);

        let out = server.ctl("publish");

        assert_eq!(out.status.code(), Some(1), "{manifest}");
        assert!(out.stdout.is_empty(), "{manifest}");
        assert!(!out.stderr.is_empty(), "{manifest}");
        assert!(server.incoming_is_empty(), "{manifest}");
    }

    server.stage(&[
        ("review.json", &artifact_manifest("link.html")),
        ("index.html", MOCKUP),
    ]);
    symlink("index.html", server.incoming().join("link.html")).unwrap();
    assert_eq!(server.ctl("publish").status.code(), Some(1));
    assert!(server.incoming_is_empty());

    fs::write(server.incoming().join("spec.md"), b"\xff\xfe").unwrap();
    server.stage(&[(
        "review.json",
        r#"{"title":"t","stage":"s","spec":"spec.md","artifacts":[]}"#,
    )]);
    assert_eq!(server.ctl("publish").status.code(), Some(1));
    assert!(server.incoming_is_empty());

    server.stage(&[("review.json", &"x".repeat(256 * 1024 + 1))]);
    assert_eq!(server.ctl("publish").status.code(), Some(1));
    assert!(server.incoming_is_empty());

    assert_eq!(server.state()["current"], 0);
    server.stage_single();
    assert_eq!(server.publish(), 1);
    assert!(!server.data.join("r/1/stray.html").exists());
    assert_eq!(
        fs::read_dir(server.data.join("r")).unwrap().count(),
        1,
        "only revision 1 exists"
    );
}

#[test]
fn the_eleventh_publish_drops_revision_one() {
    let server = Server::start();

    for n in 1..=11 {
        server.stage_single();
        assert_eq!(server.publish(), n);
    }

    let state = server.state();
    let numbers: Vec<u64> = state["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["revision"].as_u64().unwrap())
        .collect();

    assert_eq!(numbers, (2..=11).rev().collect::<Vec<_>>());
    assert!(!server.data.join("r/1").exists());
    assert!(server.data.join("r/2").exists());
    assert_eq!(server.frame_get("/r/1/index.html", "iframe").status, 404);
    assert_eq!(server.frame_get("/r/2/index.html", "iframe").status, 200);
}
