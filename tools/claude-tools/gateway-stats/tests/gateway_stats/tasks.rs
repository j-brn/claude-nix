use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

use serde_json::json;
use usage_format::{DayFile, TaskNames};

use crate::fixture::{Host, Hub, SESSION, day, fake_service, record, record_with};

const OTHER_SESSION: &str = "00000000-0000-4000-8000-000000000002";
const EMPTY_DAY: &str = r#"{"rows":[]}"#;
const INDEX: &str = r#"{"self":"alpha","machines":{}}"#;

/// The task ids of the rollup of `age` days ago.
fn ids(host: &Host, age: i64) -> Vec<String> {
    let file = DayFile::parse(&fs::read(host.tasks(day(-age))).unwrap()).unwrap();

    file.rows()
        .iter()
        .map(|row| row.project.to_string())
        .collect()
}

fn named(host: &Host) -> Vec<(String, String)> {
    let names = TaskNames::parse(host.read("state/task-names.json").as_bytes()).unwrap();

    names
        .names()
        .iter()
        .map(|(id, name)| (id.to_string(), name.to_string()))
        .collect()
}

fn pairs(names: &[(&str, &str)]) -> Vec<(String, String)> {
    names
        .iter()
        .map(|(id, name)| ((*id).to_owned(), (*name).to_owned()))
        .collect()
}

#[test]
fn tasks_are_summed_beside_a_day_that_stays_the_same() {
    let (without, with) = (Host::new(), Host::with_tasks());

    for host in [&without, &with] {
        host.transcript("demo", SESSION);
        host.task_session("task-1220-0815", SESSION);
        host.record(
            day(0),
            &[
                record(),
                record_with(json!({"sid": format!("claude:{SESSION}:agent:x")})),
                record_with(json!({"sid": format!("claude:{OTHER_SESSION}")})),
                record_with(json!({"sid": ""})),
            ],
        );
        assert_eq!(host.tick(&[]), "");
    }

    let bytes = |path| fs::read(path).unwrap();

    assert_eq!(bytes(with.local(day(0))), bytes(without.local(day(0))));
    assert_eq!(
        fs::read_to_string(with.tasks(day(0))).unwrap(),
        r#"{"rows":[{"account":"one@example.com","model":"claude-opus-5-6","project":"task-1220-0815","in":2,"out":4,"cr":6,"cw":8,"un":10,"calls":2,"usd_micro":193}]}"#
    );
    assert_eq!(
        fs::read_to_string(without.tasks(day(0))).unwrap(),
        EMPTY_DAY
    );
    assert!(!without.path("state/task-names.json").exists());
}

#[test]
fn a_day_without_its_tasks_is_rolled_up_again() {
    let host = Host::with_tasks();

    host.record(day(-1), &[record()]);
    host.append(day(-2), "");
    host.tick(&[]);
    assert_eq!(ids(&host, 1), [""; 0]);
    assert!(!host.tasks(day(-2)).exists());

    host.task_session("task-1", SESSION);
    host.tick(&[]);
    assert_eq!(ids(&host, 1), [""; 0]);

    fs::remove_file(host.tasks(day(-1))).unwrap();
    host.tick(&[]);
    assert_eq!(ids(&host, 1), ["task-1"]);
}

#[test]
fn tasks_older_than_their_day_are_summed_again() {
    let host = Host::with_tasks();
    let aside = host.path("aside");

    host.task_session("task-1", SESSION);
    host.record(day(0), &[record()]);
    host.tick(&[]);
    fs::rename(host.tasks(day(0)), &aside).unwrap();

    host.record(day(0), &[record_with(json!({"auth": "two.json"}))]);
    host.tick(&[]);
    fs::rename(aside, host.tasks(day(0))).unwrap();
    assert_eq!(ids(&host, 0), ["task-1"]);

    host.tick(&[]);
    assert_eq!(ids(&host, 0), ["task-1", "task-1"]);
}

#[test]
fn records_stay_until_the_tasks_are_written() {
    let host = Host::with_tasks();
    let blocked = host.tasks(day(-8)).with_extension("new");

    host.record(day(-8), &[record()]);
    fs::create_dir_all(&blocked).unwrap();
    assert_eq!(host.run(&["tick"], true).status.code(), Some(1));
    assert!(host.raw(day(-8)).exists());
    assert!(!host.local(day(-8)).exists());

    fs::remove_dir(blocked).unwrap();
    host.tick(&[]);
    assert!(host.tasks(day(-8)).exists());
    assert!(!host.raw(day(-8)).exists());
}

#[test]
fn records_stay_when_only_the_tasks_are_written() {
    let host = Host::with_tasks();
    let blocked = host.local(day(-8)).with_extension("new");

    host.record(day(-8), &[record()]);
    fs::create_dir_all(&blocked).unwrap();
    assert_eq!(host.run(&["tick"], true).status.code(), Some(1));
    assert!(host.raw(day(-8)).exists());
    assert!(host.tasks(day(-8)).exists());
    assert!(!host.local(day(-8)).exists());

    fs::remove_dir(blocked).unwrap();
    host.tick(&[]);
    assert!(host.local(day(-8)).exists());
    assert!(!host.raw(day(-8)).exists());
}

#[test]
fn a_file_or_an_unreadable_directory_of_sessions_counts_as_no_tasks() {
    let host = Host::with_tasks();
    let sessions = host.path("task-sessions");

    host.write("task-sessions", "");
    host.record(day(-8), &[record()]);
    assert_eq!(host.tick(&[]), "");
    assert_eq!(ids(&host, 8), [""; 0]);
    assert!(!host.raw(day(-8)).exists());

    fs::remove_file(&sessions).unwrap();
    fs::create_dir(&sessions).unwrap();
    fs::set_permissions(&sessions, Permissions::from_mode(0o000)).unwrap();
    host.record(day(-9), &[record()]);
    assert_eq!(host.tick(&[]), "");
    assert_eq!(ids(&host, 9), [""; 0]);
    assert!(!host.raw(day(-9)).exists());

    // Else the directory could not be removed with the host's.
    fs::set_permissions(&sessions, Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn a_day_gets_its_tasks_once_their_sessions_can_be_listed() {
    let host = Host::with_tasks();

    // A link to itself cannot be listed, not even by root.
    symlink("task-sessions", host.path("task-sessions")).unwrap();
    host.record(day(-8), &[record()]);

    for _ in 0..2 {
        assert_eq!(host.tick(&[]).lines().count(), 1);
        assert_eq!(ids(&host, 8), [""; 0]);
        assert!(host.raw(day(-8)).exists());
    }

    fs::remove_file(host.path("task-sessions")).unwrap();
    host.task_session("task-1", SESSION);
    assert_eq!(host.tick(&[]), "");
    assert_eq!(ids(&host, 8), ["task-1"]);
    assert!(!host.raw(day(-8)).exists());
}

#[test]
fn only_a_valid_id_is_a_task_and_a_session_of_two_is_ambiguous() {
    let host = Host::with_tasks();

    host.task_session("Task_1", SESSION);
    host.task_session("elsewhere/task-2", SESSION);
    symlink("elsewhere/task-2", host.path("task-sessions/task-2")).unwrap();
    host.record(day(0), &[record()]);
    host.tick(&[]);
    assert_eq!(ids(&host, 0), [""; 0]);

    host.task_session("task-3", SESSION);
    host.task_session("task-4", SESSION);
    host.record(day(0), &[record()]);
    host.tick(&[]);
    assert_eq!(ids(&host, 0), ["(ambiguous)"]);
}

#[test]
fn a_name_comes_late_and_outlives_its_link() {
    let host = Host::with_tasks();
    let written = |host: &Host| {
        let file = fs::metadata(host.path("state/task-names.json")).unwrap();

        file.ino()
    };

    host.task_session("task-1", SESSION);
    host.record(day(0), &[record()]);
    host.tick(&[]);
    assert!(host.stats(&[]).contains("\ntask-1  "));

    host.link_task("away-days", "task-1");
    host.link_task("up", "../task-2");
    host.link_task("Bad", "task-3");
    host.link_task("worse", "Task_4");
    host.write("tasks/task-5/notes", "");
    assert_eq!(host.tick(&[]), "");
    assert_eq!(named(&host), pairs(&[("task-1", "away-days")]));
    assert!(host.stats(&[]).contains("\naway-days (task-1)  "));

    let first = written(&host);

    fs::remove_dir_all(host.path("tasks")).unwrap();
    host.tick(&[]);
    assert_eq!(written(&host), first);
    assert!(
        host.read("report/stats.txt")
            .contains("\naway-days (task-1)  ")
    );
}

#[test]
fn names_that_cannot_be_read_do_not_stop_the_tick() {
    let host = Host::with_tasks();

    host.write("state/task-names.json", "4711-secret");
    host.link_task("usage", "task-1");
    host.record(day(0), &[record()]);

    let stderr = host.tick(&[]);

    assert!(stderr.contains("task-names.json: "), "{stderr}");
    assert!(!stderr.contains("4711"));
    assert!(host.local(day(0)).exists());
    assert_eq!(named(&host), pairs(&[("task-1", "usage")]));
    assert_eq!(host.tick(&[]), "");

    fs::remove_dir_all(host.path("tasks")).unwrap();
    host.write("tasks", "");
    assert!(host.tick(&[]).contains("the names of the tasks: "));
    assert_eq!(named(&host), pairs(&[("task-1", "usage")]));
}

#[test]
fn names_without_a_link_make_room_first() {
    let host = Host::with_tasks();
    let kept: serde_json::Map<_, _> = (0..999)
        .map(|i| (format!("old-{i:03}"), json!("old")))
        .collect();

    host.write(
        "state/task-names.json",
        json!({ "names": kept }).to_string(),
    );

    for i in 0..3 {
        host.link_task(&format!("new-{i}"), &format!("a-{i}"));
    }

    assert_eq!(host.tick(&[]), "");

    let names = named(&host);

    assert_eq!(names.len(), 1000);
    assert_eq!(names[2].0, "a-2");
    assert_eq!(names[3].0, "old-002");
}

#[test]
fn the_report_has_a_table_of_the_tasks_in_its_window() {
    let host = Host::with_tasks();
    let heading = "Tasks of this machine  ";

    host.record(day(0), &[record()]);
    host.tick(&[]);
    assert!(!host.stats(&[]).contains(heading));

    host.task_session("task-1", SESSION);
    host.record(day(-8), &[record()]);
    host.tick(&[]);
    assert!(!host.stats(&["7d"]).contains(heading));
    assert!(!host.stats(&["30d", "--by", "project"]).contains(heading));

    let text = host.stats(&["30d"]);
    let (_, table) = text.split_once(heading).unwrap();
    let lines: Vec<Vec<&str>> = table
        .lines()
        .take(4)
        .map(|line| line.split_whitespace().collect())
        .collect();

    assert_eq!(lines[1], ["task-1", "1", "2", "3", "4", "5", "1", "0.00"]);
    assert_eq!(lines[2][0], "total");
    assert!(lines[3].is_empty());
}

#[test]
fn tasks_wait_for_a_service_that_knows_them() {
    let host = Host::with_tasks();
    let (old, requests) = fake_service(|request| match request {
        "GET /v1/usage/index" => (200, INDEX.into()),
        "GET /v1/usage/tasks/index" => (404, Vec::new()),
        _ => (204, Vec::new()),
    });

    host.task_session("task-1", SESSION);
    host.link_task("usage", "task-1");
    host.record(day(0), &[record()]);
    host.record(day(-1), &[record()]);
    assert_eq!(host.sync(old, "alpha"), "");
    assert_eq!(host.sync_record()["state"], "ok");
    assert_eq!(
        host.sync_record()["succeeded_at"],
        host.sync_record()["attempted_at"]
    );
    assert_eq!(
        requests.lock().unwrap().last().unwrap(),
        "GET /v1/usage/tasks/index"
    );

    let hub = Hub::start(&["alpha"]);
    let bytes = |path| fs::read(path).unwrap();

    assert_eq!(host.sync(hub.port, "alpha"), "");

    for age in [0, 1] {
        assert_eq!(
            bytes(hub.tasks("alpha", day(-age))),
            bytes(host.tasks(day(-age)))
        );
    }

    assert_eq!(
        bytes(hub.task_names("alpha")),
        bytes(host.path("state/task-names.json"))
    );
}

#[test]
fn only_tasks_that_differ_are_sent_the_newest_first() {
    let host = Host::with_tasks();
    let equal = usage_format::Sha256Hex::of(EMPTY_DAY.as_bytes());
    let index = format!(r#"{{"days":{{"{}":"{equal}"}}}}"#, day(-1));
    let refused = format!("PUT /v1/usage/tasks/{}", day(0));
    let (port, requests) = fake_service(move |request| match request {
        "GET /v1/usage/index" => (200, INDEX.into()),
        "GET /v1/usage/tasks/index" => (200, index.clone().into()),
        request if request == refused => (400, Vec::new()),
        _ => (204, Vec::new()),
    });
    let sent = || -> Vec<String> {
        requests
            .lock()
            .unwrap()
            .drain(..)
            .filter(|request| request.starts_with("PUT /v1/usage/task"))
            .collect()
    };
    let put = |age: i64| format!("PUT /v1/usage/tasks/{}", day(-age));

    for age in 0..3 {
        host.record(day(-age), &[record()]);
    }

    assert!(host.sync(port, "alpha").contains("the tasks of "));
    assert_eq!(host.sync_record()["state"], "ok");
    assert_eq!(
        host.sync_record()["refused_task_days"],
        json!([day(0).to_string()])
    );
    assert_eq!(sent(), [put(0), put(2)]);

    host.link_task("usage", "task-1");
    host.sync(port, "alpha");
    assert_eq!(
        sent(),
        [put(2), put(0), "PUT /v1/usage/task-names".to_owned()]
    );
}

#[test]
fn a_task_index_that_is_refused_or_broken_is_a_problem() {
    for (status, body, state) in [
        (400, "", "ok"),
        (200, "<html>", "unreachable"),
        (503, "", "unreachable"),
    ] {
        let host = Host::with_tasks();
        let (port, requests) = fake_service(move |request| match request {
            "GET /v1/usage/index" => (200, INDEX.into()),
            "GET /v1/usage/tasks/index" => (status, body.into()),
            _ => (204, Vec::new()),
        });

        host.record(day(0), &[record()]);
        assert_eq!(host.sync(port, "alpha").lines().count(), 1);
        assert_eq!(host.sync_record()["state"], state);
        assert_eq!(requests.lock().unwrap().len(), 3);
    }
}

#[test]
fn a_machine_called_tasks_keeps_its_days_apart() {
    let hub = Hub::start(&["alpha", "tasks"]);
    let (alpha, tasks) = (Host::with_tasks(), Host::with_tasks());
    let bytes = |path| fs::read(path).unwrap();

    alpha.task_session("task-1", SESSION);
    alpha.record(day(0), &[record()]);
    tasks.record(day(0), &[record_with(json!({"in": 7}))]);
    tasks.record(day(-1), &[record()]);
    assert_eq!(tasks.sync(hub.port, "tasks"), "");
    assert_eq!(alpha.sync(hub.port, "alpha"), "");

    assert_eq!(
        bytes(alpha.peer("tasks", day(0))),
        bytes(tasks.local(day(0)))
    );
    assert_eq!(ids(&alpha, 0), ["task-1"]);
    assert!(!alpha.tasks(day(-1)).exists());
    assert_eq!(
        bytes(hub.tasks("alpha", day(0))),
        bytes(alpha.tasks(day(0)))
    );
    assert_eq!(bytes(hub.day("tasks", day(0))), bytes(tasks.local(day(0))));
}
