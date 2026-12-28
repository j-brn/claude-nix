use std::fs::{self, File};
use std::time::{Duration, UNIX_EPOCH};

use usage_format::{Int53, Machine};

use crate::fixture::{EMPTY_DAY, Hub, day_with};

const REPORT: &str = r#"{"fetched_at":1,"accounts":[]}"#;

#[test]
fn a_restart_keeps_the_index() {
    let mut hub = Hub::start(&["one", "two"]);

    hub.put("one", "days/2026-12-01", EMPTY_DAY);
    hub.put("one", "days/2026-12-02", &day_with(1));
    hub.put("two", "limits", REPORT);

    let mut before = hub.index("one");

    hub.restart(&["one", "two"], |state| {
        for (file, seconds) in [
            ("one/2026-12-01.json", 2_000),
            ("one/2026-12-02.json", 1_000),
            ("limits/two.json", 3_000),
        ] {
            File::options()
                .write(true)
                .open(state.join(file))
                .unwrap()
                .set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
                .unwrap();
        }
    });

    for (machine, seconds) in [("one", 2_000), ("two", 3_000)] {
        let stored = before
            .machines
            .get_mut(&Machine::new(machine).unwrap())
            .unwrap();

        stored.last_push = Int53::try_from(seconds).unwrap();
    }

    assert_eq!(hub.index("one"), before);
}

#[test]
fn a_restart_skips_what_is_not_valid() {
    let mut hub = Hub::start(&["one"]);

    hub.put("one", "days/2026-12-01", EMPTY_DAY);
    hub.restart(&["one"], |state| {
        for name in [
            "2026-12-02.json",
            "x.json",
            "2026-12-03",
            "2026-12-04.0.new",
        ] {
            fs::write(state.join("one").join(name), "{").unwrap();
        }

        fs::write(state.join("limits/one.json"), "{").unwrap();
    });

    let index = hub.index("one");
    let stored = &index.machines[&Machine::new("one").unwrap()];
    let days: Vec<String> = stored.days.keys().map(|day| day.to_string()).collect();
    let log = hub.stderr.text();

    assert_eq!(days, ["2026-12-01"]);
    assert_eq!(
        log.matches("claude-usage-hub: skipped ").count(),
        4,
        "{log}"
    );
    assert_eq!(
        hub.files("one"),
        ["2026-12-01.json", "2026-12-02.json", "2026-12-03", "x.json"]
    );
}

#[test]
fn a_machine_without_its_token_is_hidden() {
    let mut hub = Hub::start(&["one", "two"]);

    hub.put("two", "days/2026-12-01", EMPTY_DAY);
    hub.put("two", "limits", REPORT);
    hub.restart(&["one"], |_| {});

    assert!(hub.index("one").machines.is_empty());
    assert_eq!(hub.get("one", "days/two/2026-12-01").status, 404);
    assert_eq!(hub.get("two", "index").status, 401);
    assert!(!hub.metrics().body.contains("two"));
    assert_eq!(hub.files("two"), ["2026-12-01.json"]);
    assert_eq!(hub.files("limits"), ["two.json"]);
}
