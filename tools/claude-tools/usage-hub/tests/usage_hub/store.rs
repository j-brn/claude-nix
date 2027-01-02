use std::thread;

use usage_format::{DayName, MAX_BODY, Machine, Sha256Hex};

use crate::fixture::{EMPTY_DAY, Hub, day, day_with};

#[test]
fn a_day_is_stored_unchanged() {
    let hub = Hub::start(&["one", "two"]);
    let today = day(0);
    let body = day_with(7);

    assert_eq!(hub.put("one", &format!("days/{today}"), &body).status, 204);

    for machine in ["one", "two"] {
        let reply = hub.get(machine, &format!("days/one/{today}"));

        assert_eq!(reply.status, 200);
        assert_eq!(reply.header("content-type"), Some("application/json"));
        assert_eq!(reply.body, body);
    }

    let index = hub.index("two");
    let stored = &index.machines[&Machine::new("one").unwrap()];
    let name: DayName = today.parse().unwrap();

    assert_eq!(stored.days[&name], Sha256Hex::of(body.as_bytes()));
}

#[test]
fn only_a_day_from_the_first_to_tomorrow_is_stored() {
    let hub = Hub::start(&["one"]);
    let put = |day: &str| hub.put("one", &format!("days/{day}"), EMPTY_DAY).status;

    for good in ["2026-12-01", &day(0), &day(1)] {
        assert_eq!(put(good), 204, "{good}");
    }

    for bad in [
        "2026-11-30",
        &day(3),
        "2027-02-29",
        "20261205",
        "2026-12-05.json",
        "..",
        "%2e%2e",
        "..%2F..%2Fx",
        "%2Ftmp%2Fx",
        "2026-12-05%00",
        "%ff",
    ] {
        assert_eq!(put(bad), 400, "{bad}");
    }

    let mut stored = vec!["2026-12-01".to_owned(), day(0), day(1)];

    stored.sort();
    stored.dedup();
    assert_eq!(
        hub.files("one"),
        stored
            .iter()
            .map(|day| format!("{day}.json"))
            .collect::<Vec<_>>()
    );
}

#[test]
fn an_unknown_day_or_machine_is_not_found() {
    let hub = Hub::start(&["one"]);

    hub.put("one", "days/2026-12-01", EMPTY_DAY);

    for (path, status) in [
        ("days/one/2026-12-02", 404),
        ("days/two/2026-12-01", 404),
        ("days/one/x", 400),
        ("days/limits/one", 400),
        ("days/..%2Fone/2026-12-01", 400),
        ("days/one/..%2Fone%2F2026-12-01", 400),
        ("days", 404),
    ] {
        assert_eq!(hub.get("one", path).status, status, "{path}");
    }
}

#[test]
fn a_refusal_does_not_repeat_the_content() {
    let hub = Hub::start(&["one"]);
    let path = format!("days/{}", day(0));

    for body in [r#"{"rows":[],"evil":1}"#, "evil"] {
        let reply = hub.put("one", &path, body);

        assert_eq!(reply.status, 422);
        assert!(!reply.body.is_empty() && !reply.body.contains("evil"));
    }

    let reply = hub.put("one", "days/evil", EMPTY_DAY);

    assert_eq!(reply.status, 400);
    assert!(!reply.body.is_empty() && !reply.body.contains("evil"));
    assert!(hub.files("one").is_empty());
    assert!(!hub.stderr.text().contains("evil"));
}

#[test]
fn a_body_has_at_most_a_mebibyte() {
    let hub = Hub::start(&["one"]);
    let day = format!("days/{}", day(0));
    let largest = "x".repeat(MAX_BODY);

    for path in [day.as_str(), "limits", "tasks/2026-12-01", "task-names"] {
        assert_eq!(hub.put("one", path, &largest).status, 422);
        assert_eq!(hub.put("one", path, &format!("{largest}x")).status, 413);
    }

    assert!(hub.files("one").is_empty());
    assert!(hub.files("limits").is_empty());
}

#[test]
fn concurrent_uploads_leave_the_index_and_the_file_equal() {
    let hub = Hub::start(&["one", "two"]);
    let name: DayName = day(0).parse().unwrap();

    for round in 0..20 {
        thread::scope(|scope| {
            for (machine, input) in [("one", 1), ("one", 2), ("one", 3), ("two", 4)] {
                let hub = &hub;

                scope.spawn(move || {
                    let body = day_with(round * 10 + input);
                    let reply = hub.put(machine, &format!("days/{name}"), &body);

                    assert_eq!(reply.status, 204);
                });
            }
        });

        let index = hub.index("one");

        for machine in ["one", "two"] {
            let stored = hub.get("one", &format!("days/{machine}/{name}")).body;
            let hash = &index.machines[&Machine::new(machine).unwrap()].days[&name];

            assert_eq!(*hash, Sha256Hex::of(stored.as_bytes()));
            assert_eq!(hub.files(machine), [format!("{name}.json")]);
        }
    }
}
