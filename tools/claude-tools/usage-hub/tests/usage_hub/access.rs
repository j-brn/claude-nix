use std::io::{BufReader, Write};

use test_support::{connect, read_head};

use crate::fixture::{EMPTY_DAY, Hub, day, token};

#[test]
fn a_token_selects_its_machine() {
    let hub = Hub::start(&["one", "two"]);

    assert_eq!(
        hub.put("two", &format!("days/{}", day(0)), EMPTY_DAY)
            .status,
        204
    );

    for machine in ["one", "two"] {
        let index = hub.index(machine);
        let stored: Vec<&str> = index.machines.keys().map(|m| m.as_str()).collect();

        assert_eq!(index.caller.as_str(), machine);
        assert_eq!(stored, ["two"]);
    }

    assert!(hub.files("one").is_empty());
}

#[test]
fn no_route_writes_for_another_machine() {
    let hub = Hub::start(&["one", "two"]);
    let today = day(0);

    for (path, status) in [
        (format!("days/two/{today}"), 405),
        (format!("days/..%2Ftwo%2F{today}"), 400),
        ("limits/two".to_owned(), 404),
        (format!("tasks/two/{today}"), 404),
        (format!("tasks/..%2Ftwo%2F{today}"), 400),
        ("task-names/two".to_owned(), 404),
    ] {
        assert_eq!(hub.put("one", &path, EMPTY_DAY).status, status, "{path}");
    }

    assert!(hub.files("two").is_empty());
    assert!(hub.files("limits").is_empty());
    assert!(hub.files("_tasks/two").is_empty());
    assert!(hub.files("_task-names").is_empty());
}

#[test]
fn every_route_needs_a_known_token() {
    let hub = Hub::start(&["one"]);
    let day = format!("/v1/usage/days/{}", day(0));
    let bad = [
        String::new(),
        token("one"),
        "Bearer".to_owned(),
        "Bearer ".to_owned(),
        format!("Bearer {}x", token("one")),
        format!("Basic {}", token("one")),
    ];

    for authorization in &bad {
        let client = hub.client_with(vec![("Authorization", authorization.clone())]);

        for (method, path) in [
            ("GET", "/v1/usage/index"),
            ("PUT", day.as_str()),
            ("GET", "/v1/usage/days/one/2026-12-01"),
            ("GET", "/v1/usage/days/../x"),
            ("PUT", "/v1/usage/limits"),
            ("GET", "/v1/usage/tasks/index"),
            ("PUT", "/v1/usage/tasks/2026-12-01"),
            ("PUT", "/v1/usage/task-names"),
            ("POST", "/v1/usage/index"),
            ("GET", "/metrics"),
            ("GET", "/"),
        ] {
            let headers: &[_] = if authorization.is_empty() {
                &[("Authorization", "")]
            } else {
                &[]
            };
            let reply = client.request(method, path, headers, "");

            assert_eq!(reply.status, 401, "{authorization:?} {method} {path}");
            assert_eq!(reply.header("www-authenticate"), Some("Bearer"));
        }
    }
}

#[test]
fn an_unknown_token_is_refused_before_the_body() {
    let hub = Hub::start(&["one"]);
    let client = hub.client_with(vec![("Authorization", "Bearer x".to_owned())]);
    let head = client.raw_request(
        "PUT",
        &format!("/v1/usage/days/{}", day(0)),
        &[("Content-Length", "1000")],
        "",
    );
    let mut conn = connect(client.port);

    conn.write_all(head.as_bytes()).unwrap();

    let (status, _) = read_head(&mut BufReader::new(conn)).unwrap();

    assert_eq!(status, "HTTP/1.1 401 Unauthorized");
}
