use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::process::Stdio;
use std::thread;
use std::time::{Duration, SystemTime};

use host_service::job;
use serde_json::json;
use test_support::bash;

use super::{DAY, ENDED, RUNNING, job_line, start};
use crate::fixture::{Broker, REASON, UNIT, finished, reply, request, run};

const REFUSED: &str = "jail-job: refused, another host prompt is open\n";

/// `state` for a command that ended `age` ago.
fn ended(state: &str, age: Duration) -> String {
    let end = (SystemTime::now() - age)
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap();

    format!("{state} @{}", end.as_secs())
}

#[test]
fn jobs_can_be_read_and_stopped_while_a_prompt_is_open() {
    let b = Broker::start();

    b.add("train", &b.root(), RUNNING, b"step 1\n", Duration::ZERO);
    b.zenity.hold_prompt();

    thread::scope(|s| {
        let first = s.spawn(|| b.exchange(&request("echo first", &b.root())));

        assert!(b.zenity.entered());
        assert_eq!(b.job(&["list"]).0, 0);
        assert_eq!(b.job(&["logs", "train"]), run(0, "step 1\n", ""));
        assert_eq!(b.job(&["stop", "train"]), run(0, "stopping\n", ""));
        assert_eq!(b.start_job("other"), run(125, "", REFUSED));
        assert_eq!(
            b.exchange(&job_line(start("../x", "", "/missing", ""))),
            reply(125, "", REFUSED)
        );
        assert_eq!(
            b.exchange(&job_line(json!({ "job": "list", "x": 1 }))),
            reply(125, "", "jail-job: refused, another host prompt is open\n")
        );
        b.zenity.set("release", "");
        assert_eq!(first.join().unwrap(), reply(0, "first\n", ""));
    });
}

#[test]
fn jobs_of_other_repositories_do_not_show() {
    let b = Broker::start();
    let missing = run(
        125,
        "",
        "jail-job: this repository has no job named train\n",
    );
    let below = b.path("sub");

    assert_eq!(
        b.job(&["list"]),
        run(0, "this repository has no jobs\n", "")
    );

    for command in [["logs", "train"], ["stop", "train"]] {
        assert_eq!(b.job(&command), missing);
    }

    for root in ["/elsewhere", &below, b.home().to_str().unwrap()] {
        b.add("train", root, RUNNING, b"secret\n", Duration::ZERO);
    }

    assert_eq!(
        b.job(&["list"]),
        run(0, "this repository has no jobs\n", "")
    );

    for command in [["logs", "train"], ["stop", "train"]] {
        assert_eq!(b.job(&command), missing);
    }

    assert_eq!(b.systemctl_calls(), "");
}

#[test]
fn list_shows_state_time_and_gpu_newest_first() {
    let b = Broker::spawn(&bash(), |_, command| {
        command.env("CLAUDE_GPU", "1");
    });
    let hour = DAY / 24;

    b.add("eval", &b.root(), "failed failed 2 9", b"", hour);
    b.add("tune", &b.root(), &ended(ENDED, DAY - 2 * hour), b"", DAY);
    b.add("train", &b.root(), RUNNING, b"", 3 * hour);
    // Neither has a record that can be read.
    fs::create_dir(job::dir(&b.home(), "5-1")).unwrap();
    fs::write(b.home().join(job::ROOT).join("5-2"), "").unwrap();
    assert_eq!(b.start_job("new"), run(0, "started new\n", ""));

    let (code, out, err) = b.job(&["list"]);
    let rows: Vec<Vec<&str>> = out
        .lines()
        .map(|row| row.split_whitespace().collect())
        .collect();

    assert_eq!((code, &*err), (0, ""));
    assert_eq!(rows[0][..2], ["new", "running"]);
    assert_eq!(rows[0].last(), Some(&"GPU"));
    assert_eq!(
        rows[1..],
        [
            vec!["eval", "killed", "by", "SIGKILL", "0s"],
            vec!["train", "running", "3h"],
            vec!["tune", "exited", "0", "2h"]
        ]
    );
}

#[test]
fn unreadable_states_are_an_error_and_remove_nothing() {
    let b = Broker::start();
    let failed = "jail-job: the jobs cannot be read: systemctl failed with exit status: 1\n";

    b.add("train", &b.root(), ENDED, b"", 30 * DAY);
    fs::write(b.file("fail"), "").unwrap();

    assert_eq!(b.job(&["list"]), run(125, "", failed));
    assert_eq!(b.job(&["stop", "train"]), run(125, "", failed));
    assert_eq!(b.start_job("train"), run(125, "", failed));
    assert_eq!(b.start_job("other"), run(0, "started other\n", ""));
    assert_eq!(b.records().len(), 2);
}

#[test]
fn only_jobs_that_ended_long_ago_are_removed() {
    let b = Broker::start();
    let old = 15 * DAY;
    let gone = [
        b.add("exited", "/elsewhere", ENDED, b"", old),
        b.add("failed", &b.root(), "failed failed 1 1", b"", old),
        b.add("unknown", &b.root(), "inactive dead 0 0", b"", old),
    ];
    let runs = b.add("runs", &b.root(), RUNNING, b"", old);
    let recent = b.add("recent", &b.root(), ENDED, b"", 13 * DAY);
    let quiet = b.add("quiet", &b.root(), ENDED, b"", old);
    let log = File::open(job::dir(&b.home(), &quiet).join(job::LOG)).unwrap();

    log.set_modified(SystemTime::now()).unwrap();

    // Where systemd knows the end, the time of the log does not count.
    let silent = b.add("silent", &b.root(), &ended(ENDED, DAY), b"", old);
    let touched = b.add("touched", &b.root(), &ended(ENDED, old), b"", old);

    File::open(job::dir(&b.home(), &touched).join(job::LOG))
        .unwrap()
        .set_modified(SystemTime::now() + 30 * DAY)
        .unwrap();

    // Directories without a readable record go by the same rule.
    for (id, state) in [("7-1", ENDED), ("7-2", RUNNING), ("7-3", ENDED)] {
        fs::create_dir(job::dir(&b.home(), id)).unwrap();
        b.set_state(id, state);

        if id != "7-3" {
            b.date(id, old);
        }
    }

    let foreign = b.home().join(job::ROOT).join("notes");

    fs::create_dir(&foreign).unwrap();
    File::open(&foreign)
        .unwrap()
        .set_modified(SystemTime::now() - old)
        .unwrap();

    assert_eq!(b.job(&["list"]).0, 0);

    let mut left: Vec<String> = fs::read_dir(b.home().join(job::ROOT))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let mut kept = vec![
        runs,
        recent,
        quiet,
        silent,
        "7-2".into(),
        "7-3".into(),
        "notes".into(),
    ];

    left.sort();
    kept.sort();
    assert_eq!(left, kept);

    let calls = b.systemctl_calls();

    for (call, verb) in calls.lines().zip(["stop", "reset-failed"]) {
        let mut units: Vec<&str> = call
            .strip_prefix(&format!("--user {verb} "))
            .unwrap()
            .split(' ')
            .collect();
        let mut want: Vec<String> = gone.iter().map(|id| job::unit(id)).collect();

        want.extend([job::unit("7-1"), job::unit(&touched)]);
        units.sort_unstable();
        want.sort();
        assert_eq!(units, want);
    }

    assert_eq!(calls.lines().count(), 2);
}

#[test]
fn logs_prints_the_end_of_the_output() {
    let b = Broker::start();
    let numbers =
        |from: usize, to: usize| -> String { (from..=to).map(|i| format!("line {i}\n")).collect() };
    let bar: String = (0..200_000).map(|i| format!("\rstep {i}")).collect();
    let logs = [
        (String::new(), "40", String::new()),
        (numbers(1, 5), "40", numbers(1, 5)),
        (numbers(1, 100), "40", numbers(61, 100)),
        (numbers(1, 100), "1", numbers(100, 100)),
        (numbers(1, 300), "200", numbers(101, 300)),
        ("a\n\u{1b}[2Jb\u{7}".into(), "40", "a\n?[2Jb?\n".into()),
        (
            "x".repeat(3 << 20),
            "40",
            format!("{}\n", "x".repeat(16 * 1024 - 1)),
        ),
        (
            format!("{}{bar}", numbers(1, 3)),
            "2",
            "step 199999\n".into(),
        ),
        (format!("{}\r\n", numbers(1, 3)), "2", "line 3\n\n".into()),
    ];

    for (i, (log, lines, shown)) in logs.iter().enumerate() {
        let name = format!("job-{i}");

        b.add(&name, &b.root(), RUNNING, log.as_bytes(), Duration::ZERO);
        assert_eq!(
            b.job(&["logs", &name, "-n", lines]),
            run(0, shown, ""),
            "{i}"
        );
    }

    assert_eq!(
        b.exchange(&job_line(
            json!({ "job": "logs", "name": "job-4", "lines": 9_999_999 })
        )),
        reply(0, &numbers(101, 300), "")
    );
    assert_eq!(
        b.exchange(&job_line(
            json!({ "job": "logs", "name": "job-4", "lines": 0 })
        )),
        reply(0, &numbers(300, 300), "")
    );
}

#[test]
fn logs_does_not_follow_a_link() {
    let b = Broker::start();
    let id = b.add("train", &b.root(), RUNNING, b"", Duration::ZERO);
    let log = job::dir(&b.home(), &id).join(job::LOG);

    fs::write(b.file("secret"), "secret\n").unwrap();
    fs::remove_file(&log).unwrap();
    symlink(b.file("secret"), &log).unwrap();

    let (code, out, err) = b.job(&["logs", "train"]);

    assert_eq!((code, &*out), (125, ""));
    assert!(
        err.starts_with("jail-job: the job's log cannot be read: "),
        "{err}"
    );
}

#[test]
fn a_name_means_its_newest_job_and_only_a_running_one_is_stopped() {
    let b = Broker::start();

    b.add("train", &b.root(), ENDED, b"old\n", 2 * DAY);

    let id = b.add("train", &b.root(), RUNNING, b"new\n", DAY);

    assert_eq!(b.job(&["logs", "train"]), run(0, "new\n", ""));
    assert_eq!(b.job(&["stop", "train"]), run(0, "stopping\n", ""));
    assert_eq!(
        b.systemctl_calls(),
        format!("--user stop --no-block {}\n", job::unit(&id))
    );
    assert!(
        b.log
            .last_log(&format!("{UNIT} job-stop job=train id={id}"))
    );
    b.set_state(&id, "failed failed 1 143");
    assert_eq!(
        b.job(&["stop", "train"]),
        run(0, "train no longer runs: exited 143\n", "")
    );
    assert_eq!(b.systemctl_calls().lines().count(), 1);
    assert!(b.zenity.prompts().is_empty());
}

#[test]
fn a_meta_orchestrator_has_no_jobs() {
    let b = Broker::spawn(&bash(), |_, command| {
        command.arg("--meta").arg("t");
    });
    let refused = run(
        125,
        "",
        "jail-job: the meta orchestrator of a task has no jobs\n",
    );

    b.add("train", &b.root(), RUNNING, b"", Duration::ZERO);

    assert_eq!(b.start_job("other"), refused);

    for args in [&["list"][..], &["logs", "train"], &["stop", "train"]] {
        assert_eq!(b.job(args), refused);
    }

    assert!(b.zenity.prompts().is_empty() && !b.launched());
}

#[test]
fn the_client_reports_what_it_cannot_ask_for() {
    let b = Broker::start();
    let off = run(
        125,
        "",
        "jail-job: host commands are off for this session (CLAUDE_HOST_EXEC=off), and jobs need \
         them\n",
    );

    for command in [
        b.jail_job(&["list"]).env("CLAUDE_HOST_EXEC_SOCK", ""),
        b.jail_job(&["list"]).env_remove("CLAUDE_HOST_EXEC_SOCK"),
    ] {
        assert_eq!(finished(command.output().unwrap()), off);
    }

    let (code, _, err) = finished(
        b.jail_job(&["list"])
            .env("CLAUDE_HOST_EXEC_SOCK", b.path("missing.sock"))
            .output()
            .unwrap(),
    );

    assert!(
        code == 125 && err.starts_with("jail-job: broker unreachable"),
        "{err}"
    );

    for args in [
        &[][..],
        &["run"],
        &["start", "--name", "a", "true"],
        &["start", "--reason", REASON, "true"],
        &["start", "--name", "a", "--reason", REASON],
        &["logs"],
        &["logs", "a", "-n", "0"],
        &["logs", "a", "-n", "201"],
        &["stop"],
    ] {
        let status = b.jail_job(args).stderr(Stdio::null()).status().unwrap();

        assert_eq!(status.code(), Some(2), "{args:?}");
    }
}
