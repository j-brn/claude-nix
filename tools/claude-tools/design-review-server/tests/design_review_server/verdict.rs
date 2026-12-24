use serde_json::{Value, json};

use crate::fixture::{Server, TASK, result_line};

#[test]
fn a_stale_or_second_verdict_conflicts() {
    let server = Server::start();

    assert_eq!(
        server
            .verdict(&json!({"revision": 0, "verdict": "feedback"}))
            .status,
        409
    );
    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "feedback"}))
            .status,
        409
    );

    server.stage_single();
    server.publish();
    server.stage_single();
    server.publish();

    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "feedback"}))
            .status,
        409
    );

    let first =
        server.verdict(&json!({"revision": 2, "verdict": "feedback", "comment": "more air"}));

    assert_eq!(first.status, 200, "{}", first.body);
    assert_eq!(
        server
            .verdict(&json!({"revision": 2, "verdict": "approve"}))
            .status,
        409
    );

    let state = server.state();

    assert_eq!(
        state["revisions"][0]["verdict"],
        json!({"verdict": "feedback", "variant": null, "comment": "more air", "comments": []})
    );
    assert_eq!(state["revisions"][1]["verdict"], Value::Null);
}

fn changed_area(area: &Value, change: impl FnOnce(&mut Value)) -> Value {
    let mut area = area.clone();

    change(&mut area);
    area
}

fn area_verdict(file: &str, areas: &[Value]) -> Value {
    let comments: Vec<Value> = areas
        .iter()
        .map(|area| json!({"file": file, "text": "x", "area": area}))
        .collect();

    json!({"revision": 1, "verdict": "feedback", "comments": comments})
}

/// Verdicts that each carry one area with one thing wrong with it.
fn refused_area_verdicts(mockup: &Value, shot: &Value) -> Vec<Value> {
    let mut refused = Vec::new();

    for change in [
        &(|a: &mut Value| a["extra"] = json!(1)) as &dyn Fn(&mut Value),
        &|a| a["reported_by_mockup"]["extra"] = json!(1),
        &|a| a["reported_by_mockup"]["elements"][0]["extra"] = json!(1),
        &|a| a["rect"] = json!([4294967295u32, 0, 10, 10]),
        &|a| a["rect"][0] = json!(1.5),
        &|a| a["rect"][0] = json!(-1),
        &|a| a["rect"][0] = json!("1"),
        &|a| a["rect"] = json!([1271, 0, 10, 10]),
        &|a| a["rect"] = json!([0, 791, 10, 10]),
        &|a| a["rect"] = json!([0, 0, 1281, 10]),
        &|a| a["rect"] = json!([0, 0, 10, 801]),
        &|a| a["rect"] = json!([0, 0, 0, 10]),
        &|a| a["rect"] = json!([0, 0, 10, 0]),
        &|a| a["size"] = json!([0, 800]),
        &|a| a["size"] = json!([1280, 0]),
        &|a| a["size"] = json!([1_000_001, 800]),
        &|a| a["reported_by_mockup"]["scroll"] = json!([10_000_001, 0]),
        &|a| {
            a["reported_by_mockup"]["elements"] =
                json!(vec![json!({"selector": "p", "text": "t"}); 5])
        },
        &|a| a["reported_by_mockup"]["elements"][0]["selector"] = json!("s".repeat(101)),
        &|a| a["reported_by_mockup"]["elements"][0]["text"] = json!("t".repeat(81)),
        &|a| a["reported_by_mockup"]["elements"][0]["text"] = json!("a\u{0}b"),
        &|a| a["reported_by_mockup"]["elements"][0]["text"] = json!("a\u{202E}b"),
        &|a| a["reported_by_mockup"]["elements"][0]["selector"] = json!("p\u{E0041}"),
        &|a| a["reported_by_mockup"]["path"] = json!("../index.html"),
        &|a| a["reported_by_mockup"]["path"] = json!(".x.html"),
        &|a| a["reported_by_mockup"]["path"] = json!("a/.b.html"),
        &|a| a["reported_by_mockup"]["path"] = json!("a//b.html"),
        &|a| a["reported_by_mockup"]["path"] = json!("index.htm"),
        &|a| a["reported_by_mockup"]["path"] = json!(format!("{}.html", "p".repeat(196))),
        &|a| _ = a.as_object_mut().unwrap().remove("theme"),
        &|a| a["theme"] = Value::Null,
        &|a| _ = a.as_object_mut().unwrap().remove("navigated"),
        &|a| a["revision"] = json!(0),
    ] {
        refused.push(area_verdict("index.html", &[changed_area(mockup, change)]));
    }

    for change in [
        &(|a: &mut Value| a["reported_by_mockup"] = mockup["reported_by_mockup"].clone())
            as &dyn Fn(&mut Value),
        &|a| a["theme"] = json!("dark"),
        &|a| a["navigated"] = json!(false),
        &|a| a["navigated"] = json!(true),
    ] {
        refused.push(area_verdict("shot.png", &[changed_area(shot, change)]));
    }

    refused
}

#[test]
fn invalid_verdicts_are_refused() {
    let server = Server::start();

    server.stage_many();
    server.publish();

    for body in [
        json!({"revision": 1, "verdict": "maybe"}),
        json!({"revision": 1, "verdict": "none"}),
        json!({"revision": 1}),
        json!({"revision": "1", "verdict": "approve"}),
        json!({"revision": 1, "verdict": "feedback", "comments": [{"file": "spec.md", "text": "x"}]}),
        json!({"revision": 1, "verdict": "feedback", "comments": [{"file": "other.html", "text": "x"}]}),
        json!({"revision": 1, "verdict": "feedback", "comments": [{"file": "index.html"}]}),
    ] {
        let reply = server.verdict(&body);

        assert_eq!(reply.status, 400, "{body}");
        assert!(!reply.body.is_empty());
    }

    let mockup = json!({"revision": 1, "rect": [0, 0, 10, 10], "size": [1280, 800],
                        "theme": "dark", "navigated": false, "reported_by_mockup": {
                            "scroll": [0, 0], "path": "index.html",
                            "elements": [{"selector": "p", "text": "t"}]}});
    let shot = json!({"revision": 1, "rect": [0, 0, 10, 10], "size": [1600, 900]});
    let refused = refused_area_verdicts(&mockup, &shot);

    let full = area_verdict("index.html", &vec![mockup.clone(); 20]);
    let mut more = full.clone();
    let mut most = full.clone();

    more["comments"]
        .as_array_mut()
        .unwrap()
        .push(full["comments"][0].clone());

    for i in 0..9 {
        let file = format!("m{i}.html");

        most["comments"].as_array_mut().unwrap().extend(
            area_verdict(&file, &vec![mockup.clone(); 20])["comments"]
                .as_array()
                .unwrap()
                .iter()
                .cloned(),
        );
    }

    most["comments"]
        .as_array_mut()
        .unwrap()
        .push(json!({"file": "shot.png", "text": "x", "area": shot}));

    for (body, reason) in [
        (
            more,
            "area 21 on index.html: more than 20 areas on one file",
        ),
        (
            most,
            "area 1 on shot.png: more than 200 areas in the verdict",
        ),
        (
            area_verdict(
                "index.html",
                &[
                    mockup.clone(),
                    changed_area(&mockup, |a| a["revision"] = json!(2)),
                ],
            ),
            "area 2 on index.html: revision 2 is not one of 1 to 1",
        ),
    ] {
        let reply = server.verdict(&body);

        assert_eq!((reply.status, reply.body.as_str()), (400, reason));
    }

    for body in refused {
        let reply = server.verdict(&body);

        assert_eq!(reply.status, 400, "{body}");
        assert!(!reply.body.is_empty());
    }

    assert_eq!(
        server
            .request("POST", "/__dr/verdict", &[], "not json")
            .status,
        400
    );

    let large = json!({"revision": 1, "verdict": "feedback", "comment": "x".repeat(256 * 1024)});

    assert_eq!(server.verdict(&large).status, 413);
    assert_eq!(server.state()["revisions"][0]["verdict"], Value::Null);
}

#[test]
fn a_verdict_with_areas_reaches_state_and_the_result_line() {
    let server = Server::start();

    server.stage_single();
    server.publish();

    let drawn = json!({"revision": 1, "rect": [120, 300, 200, 80], "size": [390, 844],
                       "theme": "dark", "navigated": false, "reported_by_mockup": {
                           "scroll": [0, 640], "path": "index.html",
                           "elements": [{"selector": "main > p.lead", "text": "Welcome"}]}});
    let unreported = json!({"revision": 1, "rect": [0, 0, 390, 844], "size": [390, 844],
                            "theme": "light", "navigated": true});
    let pathless = |path: Value| {
        json!({"revision": 1, "rect": [1, 2, 3, 4], "size": [390, 844], "theme": "dark",
               "navigated": false,
               "reported_by_mockup": {"scroll": [0, 0], "path": path, "elements": []}})
    };
    let shot = json!({"revision": 1, "rect": [10, 10, 50, 40], "size": [1600, 900]});
    let reply = server.verdict(&json!({
        "revision": 1, "verdict": "feedback", "variant": null, "comment": "", "comments": [
            {"file": "index.html", "text": "general"},
            {"file": "index.html", "text": "too tight", "area": drawn},
            {"file": "index.html", "text": "", "area": unreported},
            {"file": "index.html", "text": "no path", "area": pathless(Value::Null)},
            {"file": "shot.png", "text": "logo", "area": {"revision": 1, "rect": [10, 10, 50, 40],
                "size": [1600, 900], "theme": null, "navigated": null,
                "reported_by_mockup": null}}],
    }));

    assert_eq!(reply.status, 200, "{}", reply.body);

    let mut pathless = pathless(Value::Null);

    pathless["reported_by_mockup"]
        .as_object_mut()
        .unwrap()
        .remove("path");

    let comments = json!([
        {"file": "index.html", "title": "The page", "text": "general"},
        {"file": "index.html", "title": "The page", "text": "too tight", "area": drawn},
        {"file": "index.html", "title": "The page", "text": "", "area": unreported},
        {"file": "index.html", "title": "The page", "text": "no path", "area": pathless},
        {"file": "shot.png", "title": "Screenshot", "text": "logo", "area": shot},
    ]);

    assert_eq!(
        server.state()["revisions"][0]["verdict"],
        json!({"verdict": "feedback", "variant": null, "comment": "", "comments": comments})
    );
    assert_eq!(
        result_line(server.spawn_ctl("wait")),
        json!({"task": TASK, "revision": 1, "stage": "final", "verdict": "feedback",
               "variant": null, "comment": "", "comments": comments})
    );
}

#[test]
fn area_limits_are_inclusive() {
    let server = Server::start();

    server.stage_many();
    server.publish();
    server.stage_many();
    server.publish();

    // The neighbours of every refused range, which must pass.
    let text: String = "\u{AC}\u{AE}\u{61B}\u{61D}\u{180D}\u{180F}\u{200A}\u{2010}\u{2027}\u{202F}\u{205F}\u{206A}\u{FDFF}\u{FE10}\u{FEFE}\u{FFF8}\u{FFFC}\u{DFFFF}\u{E0080}\u{E00FF}\u{E01F0}"
        .chars()
        .cycle()
        .take(80)
        .collect();
    let max = 1_000_000;
    let path = format!("{}/{}.html", "d".repeat(100), "p".repeat(94));
    let reported = json!({"scroll": [10_000_000, 10_000_000], "path": path,
                          "elements": vec![json!({"selector": "s".repeat(100), "text": text}); 4]});
    let area = |i: u32, mockup: bool| {
        let rect = if i.is_multiple_of(2) {
            [0, 0, max, max]
        } else {
            [max - 1, max - 1, 1, 1]
        };
        let mut area = json!({"revision": 1 + i % 2, "rect": rect, "size": [max, max]});

        if mockup {
            area["theme"] = json!("light");
            area["navigated"] = json!(true);
        }

        if mockup && i == 0 {
            area["reported_by_mockup"] = reported.clone();
        }

        area
    };
    let mut comments = vec![json!({"file": "index.html", "text": "general"})];

    for file in ["index.html", "shot.png"]
        .into_iter()
        .map(String::from)
        .chain((0..8).map(|i| format!("m{i}.html")))
    {
        let mockup = file.ends_with(".html");

        comments
            .extend((0..20).map(|i| json!({"file": file, "text": "", "area": area(i, mockup)})));
    }

    let reply =
        server.verdict(&json!({"revision": 2, "verdict": "feedback", "comments": comments}));

    assert_eq!(reply.status, 200, "{}", reply.body);

    let state = server.state();
    let taken = state["revisions"][0]["verdict"]["comments"]
        .as_array()
        .unwrap();

    assert_eq!(taken.len(), 201);
    assert_eq!(taken[1]["area"], area(0, true));
    assert_eq!(taken[200]["area"], area(19, true));
}

#[test]
fn approve_on_several_variants_needs_a_pick() {
    let server = Server::start();

    server.stage_variants();
    server.publish();

    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "approve"}))
            .status,
        400
    );
    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "approve", "variant": null}))
            .status,
        400
    );
    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "approve", "variant": "B"}))
            .status,
        200
    );
}

#[test]
fn the_variant_must_belong_to_the_current_stage() {
    let server = Server::start();

    server.stage_variants();
    server.publish();

    for variant in ["C", "Z", ""] {
        assert_eq!(
            server
                .verdict(&json!({"revision": 1, "verdict": "feedback", "variant": variant}))
                .status,
            400,
            "{variant}"
        );
    }

    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "feedback"}))
            .status,
        200
    );
}

#[test]
fn a_stage_without_variants_takes_no_variant() {
    let server = Server::start();

    server.stage_single();
    server.publish();

    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "approve", "variant": "A"}))
            .status,
        400
    );
    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "approve"}))
            .status,
        200
    );
}

#[test]
fn groups_ask_for_no_pick_and_are_no_variant() {
    let server = Server::start();

    server.stage(&[
        (
            "review.json",
            r#"{"title":"Hint","stage":"build","artifacts":[
{"file":"en.png","stage":"build","group":"English","title":"Desktop"},
{"file":"de.png","stage":"build","group":"German","title":"Desktop"}]}"#,
        ),
        ("en.png", "png"),
        ("de.png", "png"),
    ]);
    server.publish();

    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "approve", "variant": "English"}))
            .status,
        400
    );
    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "approve"}))
            .status,
        200
    );
    assert_eq!(
        server.state()["revisions"][0]["verdict"],
        json!({"verdict": "approve", "variant": null, "comment": "", "comments": []})
    );
}

#[test]
fn groups_inside_variants_still_need_a_pick() {
    let server = Server::start();

    server.stage(&[
        (
            "review.json",
            r#"{"title":"Hint","stage":"build","artifacts":[
{"file":"a/en.png","stage":"build","variant":"A","group":"English","title":"Desktop"},
{"file":"a/de.png","stage":"build","variant":"A","group":"German","title":"Desktop"},
{"file":"b/en.png","stage":"build","variant":"B","group":"English","title":"Desktop"},
{"file":"b/de.png","stage":"build","variant":"B","group":"German","title":"Desktop"}]}"#,
        ),
        ("a/en.png", "png"),
        ("a/de.png", "png"),
        ("b/en.png", "png"),
        ("b/de.png", "png"),
    ]);
    server.publish();

    for variant in [Value::Null, json!("German")] {
        assert_eq!(
            server
                .verdict(&json!({"revision": 1, "verdict": "approve", "variant": variant}))
                .status,
            400,
            "{variant}"
        );
    }

    assert_eq!(
        server
            .verdict(&json!({"revision": 1, "verdict": "approve", "variant": "A"}))
            .status,
        200
    );
}
