use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::time::SystemTime;

use serde_json::json;
use usage_format::{DayFile, Row};

use crate::fixture::{Host, SESSION, day, record, record_with};

fn names<'a>(file: &'a DayFile) -> Vec<(&'a str, &'a str, &'a str)> {
    let name = |row: &'a Row| {
        (
            row.account.as_str(),
            row.model.as_str(),
            row.project.as_str(),
        )
    };

    file.rows().iter().map(name).collect()
}

fn projects(file: &DayFile) -> Vec<&str> {
    file.rows().iter().map(|row| row.project.as_str()).collect()
}

#[test]
fn records_become_a_priced_day() {
    let host = Host::new();
    let subagent = json!({"sid": format!("claude:{SESSION}:agent:x"), "ok": false});

    host.transcript("-home-me-demo", SESSION);
    host.record(day(0), &[record(), record_with(subagent)]);

    assert_eq!(host.tick(&[]), "");
    // Each call costs 1 * 4 + 2 * 20 + 3 * 0.2 + 4 * 8 + 5 * 4 = 96.6 millionths of a dollar.
    assert_eq!(
        fs::read_to_string(host.local(day(0))).unwrap(),
        r#"{"rows":[{"account":"one@example.com","model":"claude-opus-5-6","project":"-home-me-demo","in":2,"out":4,"cr":6,"cw":8,"un":10,"calls":2,"usd_micro":193}]}"#
    );
    assert!(host.read("report/stats.txt").contains("-home-me-demo"));
}

#[test]
fn a_call_without_counts_by_kind_is_counted() {
    let host = Host::new();
    let mismatch = json!({"in": 0, "out": 0, "cr": 0, "cw": 0, "un": 1000});
    let failed = json!({"in": 0, "out": 0, "cr": 0, "cw": 0, "un": 0, "sid": "", "ok": false});

    host.transcript("demo", SESSION);
    host.record(day(0), &[record_with(mismatch), record_with(failed)]);

    assert_eq!(host.tick(&[]), "");
    // The unclassified tokens cost the input rate: 1000 * 4 millionths of a dollar.
    assert_eq!(
        fs::read_to_string(host.local(day(0))).unwrap(),
        r#"{"rows":[{"account":"one@example.com","model":"claude-opus-5-6","project":"(unknown)","in":0,"out":0,"cr":0,"cw":0,"un":0,"calls":1,"usd_micro":0},{"account":"one@example.com","model":"claude-opus-5-6","project":"demo","in":0,"out":0,"cr":0,"cw":0,"un":1000,"calls":1,"usd_micro":4000}]}"#
    );
}

#[test]
fn a_late_record_is_added_and_an_equal_day_is_not_written_again() {
    let host = Host::new();
    let written = |host: &Host| {
        fs::metadata(host.local(day(-1)))
            .unwrap()
            .modified()
            .unwrap()
    };

    host.record(day(-1), &[record()]);
    host.tick(&[]);

    let first = fs::read(host.local(day(-1))).unwrap();

    assert_eq!(
        written(&host),
        fs::metadata(host.raw(day(-1))).unwrap().modified().unwrap()
    );
    host.write("usage/accounts.json", "[]");
    host.tick(&[]);
    assert_eq!(fs::read(host.local(day(-1))).unwrap(), first);

    host.record(day(-1), &[record()]);
    host.tick(&[]);
    assert_eq!(u64::from(host.day(day(-1)).rows()[0].calls), 2);
}

#[test]
fn a_broken_line_is_skipped_and_counted() {
    let host = Host::new();
    let mut missing = record();

    missing.as_object_mut().unwrap().remove("cw");
    host.append(day(0), "{\"t\":1,\"auth\":\"on\n\nnull\n[1]\n");
    host.append(day(0), &format!("{}\n", "x".repeat(200_000)));
    host.record(
        day(0),
        &[
            missing,
            record_with(json!({"in": -1})),
            record_with(json!({"in": 1.5})),
            record_with(json!({"in": 9_007_199_254_740_993_u64})),
            record_with(json!({"further": {"key": 1}})),
        ],
    );
    host.append(day(0), &record().to_string());

    assert_eq!(
        host.tick(&[]),
        format!(
            "claude-gateway-stats: broken lines skipped in the records of {}: 8\n",
            day(0)
        )
    );
    assert_eq!(u64::from(host.day(day(0)).rows()[0].calls), 2);
}

#[test]
fn hostile_names_cannot_leave_their_place() {
    let host = Host::new();
    let traversal = json!({"sid": "claude:../../../etc/passwd", "model": "../\u{1b}[2J"});

    host.transcript("a project; rm", SESSION);
    host.write("projects/stray.jsonl", "");
    host.write(&format!("elsewhere/{SESSION}.jsonl"), "");
    std::os::unix::fs::symlink(host.path("elsewhere"), host.path("projects/link")).unwrap();
    host.record(
        day(0),
        &[
            record(),
            record_with(traversal),
            record_with(json!({"auth": "\"\\\né.json", "sid": ""})),
        ],
    );
    host.tick(&[]);

    assert_eq!(
        names(&host.day(day(0))),
        [
            ("????", "claude-opus-5-6", "(unknown)"),
            ("one@example.com", "(other)", "(unknown)"),
            ("one@example.com", "claude-opus-5-6", "(other)"),
        ]
    );
}

#[test]
fn sessions_are_unknown_until_the_projects_can_be_listed() {
    let host = Host::new();

    fs::remove_dir(host.path("projects")).unwrap();
    host.write("projects", "");
    host.record(day(0), &[record()]);
    assert_eq!(host.tick(&[]).lines().count(), 1);
    assert_eq!(projects(&host.day(day(0))), ["(unknown)"]);
    assert_eq!(host.tick(&[]).lines().count(), 1);

    fs::remove_file(host.path("projects")).unwrap();
    host.transcript("demo", SESSION);
    assert_eq!(host.tick(&[]), "");
    assert_eq!(projects(&host.day(day(0))), ["demo"]);

    host.write("projects/stray", "");
    fs::create_dir(host.path("projects/locked")).unwrap();
    fs::set_permissions(host.path("projects/locked"), Permissions::from_mode(0o000)).unwrap();
    host.record(day(0), &[record()]);
    assert_eq!(host.tick(&[]), "");
    assert_eq!(projects(&host.day(day(0))), ["demo"]);

    // Else the directory could not be removed with the host's.
    fs::set_permissions(host.path("projects/locked"), Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn a_session_in_two_projects_is_ambiguous() {
    let host = Host::new();

    host.transcript("one", SESSION);
    host.transcript("two", SESSION);
    host.record(day(0), &[record()]);
    host.tick(&[]);

    assert_eq!(projects(&host.day(day(0))), ["(ambiguous)"]);
}

#[test]
fn an_account_is_named_by_what_tells_it_apart() {
    let host = Host::new();
    let account = |stem, email, organization| json!({"stem": stem, "type": "claude", "email": email, "organization": organization});
    let by = |auth| record_with(json!({"auth": auth}));

    host.accounts(&json!([
        account("a", "same@example.com", "Org A"),
        account("b", "same@example.com", "Org B"),
        account("c", "same@example.com", ""),
        account("d", "", ""),
        account("e", "single@example.com", "Org A"),
        account("f", "twice@example.com", "Org"),
        account("g", "twice@example.com", "Org"),
        account("h", "m\u{fc}ller@example.com", ""),
        account("i", "m\u{f6}ller@example.com", ""),
    ]));
    host.record(
        day(0),
        &[
            "a.json",
            "b.json",
            "c.json",
            "d.json",
            "e.json",
            "f.json",
            "gone.json",
            "h.json",
            "i.json",
        ]
        .map(by),
    );
    host.record(
        day(0),
        &[record_with(
            json!({"auth": "claude:apikey:0123", "model": "Qwen/Qwen3.5:9B"}),
        )],
    );
    host.tick(&[]);

    let file = host.day(day(0));
    let accounts: Vec<&str> = file.rows().iter().map(|row| row.account.as_str()).collect();

    assert_eq!(
        accounts,
        [
            "c",
            "d",
            "f",
            "gone",
            "h",
            "hetzner",
            "i",
            "same@example.com (Org A)",
            "same@example.com (Org B)",
            "single@example.com",
        ]
    );
    assert_eq!(file.rows()[5].model.as_str(), "Qwen/Qwen3.5:9B");
    assert_eq!(file.rows()[5].usd_micro, None);
}

#[test]
fn a_model_variant_has_the_price_of_its_model() {
    let host = Host::new();

    host.record(
        day(0),
        &[record_with(json!({"model": "claude-opus-5-6[1m]"}))],
    );
    host.tick(&[]);

    let file = host.day(day(0));

    assert_eq!(file.rows()[0].model.as_str(), "(other)");
    assert_eq!(file.rows()[0].usd_micro.map(u64::from), Some(97));

    host.record(day(0), &[record_with(json!({"model": "un known"}))]);
    host.tick(&[]);
    assert_eq!(host.day(day(0)).rows()[0].usd_micro, None);
}

#[test]
fn a_flood_of_names_stays_within_the_limits_of_a_day() {
    let host = Host::new();
    let session = |i| format!("{i:08x}-0000-4000-8000-000000000000");
    let records: Vec<_> = (0..6000)
        .map(|i| {
            record_with(json!({
                "in": i,
                "auth": format!("{}{}.json", "a".repeat(120), i % 25),
                "model": format!("m{}", i % 37),
                "sid": format!("claude:{}", session(i % 300)),
            }))
        })
        .collect();

    for i in 0..300 {
        host.transcript(&format!("{}{i:03}", "p".repeat(80)), &session(i));
    }

    host.accounts(&json!([]));
    host.record(day(0), &records);
    host.tick(&[]);

    let bytes = fs::read(host.local(day(0))).unwrap();
    let file = host.day(day(0));
    let calls: u64 = file.rows().iter().map(|row| u64::from(row.calls)).sum();

    assert_eq!(calls, 6000);
    assert!(file.rows().len() > 200);

    let mut reversed = records;

    reversed.reverse();
    fs::remove_file(host.raw(day(0))).unwrap();
    host.record(day(0), &reversed);
    host.tick(&[]);
    assert_eq!(fs::read(host.local(day(0))).unwrap(), bytes);
}

#[test]
fn records_are_removed_once_old_and_rolled_up() {
    let host = Host::new();

    for age in [0, 7, 8] {
        host.record(day(-age), &[record()]);
    }

    // A rollup that cannot be written keeps its records.
    host.record(day(-9), &[record()]);
    fs::create_dir_all(host.local(day(-9))).unwrap();
    fs::File::open(host.local(day(-9)))
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();

    let output = host.run(&["tick"], true);

    assert_eq!(output.status.code(), Some(1));
    assert!(host.path("report/stats.txt").is_file());
    assert!(host.raw(day(0)).exists());
    assert!(host.raw(day(-7)).exists());
    assert!(!host.raw(day(-8)).exists());
    assert!(host.raw(day(-9)).exists());
    assert!(host.local(day(-8)).is_file());

    fs::remove_dir(host.local(day(-9))).unwrap();
    host.tick(&[]);
    assert!(!host.raw(day(-9)).exists());
}

#[test]
fn a_day_without_records_is_never_written_and_removed_once_old_and_empty() {
    let host = Host::new();

    for (age, lines) in [(0, ""), (1, "{\n"), (8, ""), (9, "{\n")] {
        host.append(day(-age), lines);
    }

    host.tick(&[]);

    for age in [0, 1, 8, 9] {
        assert!(!host.local(day(-age)).exists());
        assert_eq!(host.raw(day(-age)).exists(), age != 8);
    }

    host.record(day(0), &[record()]);
    host.tick(&[]);

    let kept = fs::read(host.local(day(0))).unwrap();

    fs::write(host.raw(day(0)), "").unwrap();
    host.tick(&[]);
    assert_eq!(fs::read(host.local(day(0))).unwrap(), kept);
}

#[test]
fn a_day_gets_its_labels_once_they_can_be_read() {
    let host = Host::new();
    let account = |host: &Host| host.day(day(-8)).rows()[0].account.to_string();
    let accounts = host.read("usage/accounts.json");

    host.write("usage/accounts.json", "[{");
    host.record(day(-8), &[record()]);

    for _ in 0..2 {
        assert_eq!(host.tick(&[]).lines().count(), 1);
        assert_eq!(account(&host), "one");
        assert!(host.raw(day(-8)).exists());
    }

    host.write("usage/accounts.json", accounts);
    assert_eq!(host.tick(&[]), "");
    assert_eq!(account(&host), "one@example.com");
    assert!(!host.raw(day(-8)).exists());
}

#[test]
fn a_failed_rollup_is_named_even_when_the_report_fails_too() {
    let host = Host::new();

    host.write("prices.json", "{");
    host.write("report", "");

    let output = host.run(&["tick"], true);
    let stderr = String::from_utf8(output.stderr).unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(stderr.contains("prices.json"));
    assert!(stderr.contains("writing the report"));
}

#[test]
fn a_second_tick_leaves_the_first_alone() {
    let host = Host::new();

    host.record(day(0), &[record()]);
    host.write("state/stats.lock", "");

    let lock = fs::File::open(host.path("state/stats.lock")).unwrap();

    lock.lock().unwrap();
    assert_eq!(host.tick(&[]), "");
    assert!(!host.local(day(0)).exists());

    drop(lock);
    host.tick(&[]);
    assert!(host.local(day(0)).exists());
}
