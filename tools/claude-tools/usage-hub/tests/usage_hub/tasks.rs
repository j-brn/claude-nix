use usage_format::{DayName, MAX_TASK_NAMES, Sha256Hex, TaskIndex};

use crate::fixture::{EMPTY_DAY, Hub, day, day_with};

const NAMES: &str = r#"{"names":{"task-1220-0815":"away-days"}}"#;

fn task_day(input: u64) -> String {
    day_with(input).replace(r#""project":"p""#, r#""project":"task-1220-0815""#)
}

fn task_index(hub: &Hub, machine: &str) -> Vec<(String, Sha256Hex)> {
    let reply = hub.get(machine, "tasks/index");

    assert_eq!(reply.status, 200);
    assert_eq!(reply.header("content-type"), Some("application/json"));

    TaskIndex::parse(reply.body.as_bytes())
        .unwrap()
        .days
        .into_iter()
        .map(|(day, hash)| (day.to_string(), hash))
        .collect()
}

fn task_samples(hub: &Hub) -> Vec<String> {
    hub.metrics()
        .body
        .lines()
        .filter_map(|line| line.strip_prefix("claude_usage_task_tokens{window=\"30d\","))
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_machine_sees_only_its_own_task_days() {
    let hub = Hub::start(&["one", "two"]);
    let today = day(0);
    let body = task_day(7);

    assert_eq!(hub.put("one", &format!("tasks/{today}"), &body).status, 204);
    assert_eq!(
        task_index(&hub, "one"),
        [(today.clone(), Sha256Hex::of(body.as_bytes()))]
    );
    assert_eq!(hub.get("two", "tasks/index").body, r#"{"days":{}}"#);

    for (path, status) in [
        (format!("tasks/{today}"), 405),
        (format!("tasks/one/{today}"), 404),
        ("task-names".to_owned(), 405),
        (format!("days/one/{today}"), 404),
        (format!("days/_tasks/{today}"), 400),
    ] {
        assert_eq!(hub.get("two", &path).status, status, "{path}");
    }
}

#[test]
fn task_pushes_leave_the_index_unchanged() {
    let hub = Hub::start(&["one", "two"]);
    let today = day(0);

    hub.put("one", &format!("days/{today}"), EMPTY_DAY);

    let before = hub.get("one", "index").body;

    // The time of a push has whole seconds.
    std::thread::sleep(std::time::Duration::from_millis(1100));

    for machine in ["one", "two"] {
        assert_eq!(
            hub.put(machine, &format!("tasks/{today}"), &task_day(1))
                .status,
            204
        );
        assert_eq!(hub.put(machine, "task-names", NAMES).status, 204);
    }

    assert_eq!(hub.get("one", "index").body, before);
}

#[test]
fn a_restart_keeps_the_task_days_and_names() {
    let mut hub = Hub::start(&["one", "two"]);
    let today = day(0);

    for machine in ["one", "two"] {
        hub.put(machine, &format!("tasks/{today}"), &task_day(7));
        hub.put(machine, "task-names", NAMES);
    }

    let before = task_index(&hub, "one");

    hub.restart(&["one"], |_| {});

    assert_eq!(before.len(), 1);
    assert_eq!(task_index(&hub, "one"), before);
    assert_eq!(
        task_samples(&hub),
        [r#"machine="one",task="task-1220-0815",name="away-days"} 7"#]
    );
    assert_eq!(hub.files("_tasks/two"), [format!("{today}.json")]);
    assert_eq!(hub.files("_task-names"), ["one.json", "two.json"]);
}

#[test]
fn bad_task_days_and_names_are_refused() {
    let hub = Hub::start(&["one"]);
    let name = |i| format!(r#""t{i:04}":"n""#);
    let names = |count| {
        let names: Vec<String> = (0..count).map(name).collect();

        format!(r#"{{"names":{{{}}}}}"#, names.join(","))
    };

    assert_eq!(hub.put("one", "tasks/2026-11-30", EMPTY_DAY).status, 400);
    assert_eq!(hub.put("one", "tasks/index", EMPTY_DAY).status, 405);
    assert_eq!(hub.put("one", "tasks/2026-12-01", NAMES).status, 422);

    for bad in [r#"{"names":{"../x":"n"}}"#, &names(MAX_TASK_NAMES + 1)] {
        assert_eq!(hub.put("one", "task-names", bad).status, 422, "{bad}");
    }

    assert!(hub.files("_tasks/one").is_empty());
    assert!(hub.files("_task-names").is_empty());
    assert_eq!(
        hub.put("one", "task-names", &names(MAX_TASK_NAMES)).status,
        204
    );
}

#[test]
fn the_last_names_replace_the_earlier_ones() {
    let hub = Hub::start(&["one"]);

    hub.put("one", &format!("tasks/{}", day(-1)), &task_day(1));
    hub.put("one", &format!("tasks/{}", day(0)), &task_day(2));
    hub.put("one", "task-names", NAMES);
    hub.put("one", "task-names", r#"{"names":{"other":"n"}}"#);

    assert_eq!(
        task_samples(&hub),
        [r#"machine="one",task="task-1220-0815",name="task-1220-0815"} 3"#]
    );
}

#[test]
fn a_machine_called_tasks_keeps_its_days_apart() {
    let hub = Hub::start(&["one", "tasks"]);
    let today: DayName = day(0).parse().unwrap();

    hub.put("one", &format!("tasks/{today}"), &task_day(1));
    hub.put("tasks", &format!("days/{today}"), &day_with(2));

    let index = hub.index("one");
    let machines: Vec<&str> = index.machines.keys().map(|m| m.as_str()).collect();

    assert_eq!(machines, ["tasks"]);
    assert_eq!(
        hub.get("one", &format!("days/tasks/{today}")).body,
        day_with(2)
    );
    assert!(task_index(&hub, "tasks").is_empty());
    assert_eq!(
        task_samples(&hub),
        [r#"machine="one",task="task-1220-0815",name="task-1220-0815"} 1"#]
    );
}
