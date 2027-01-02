use std::fs;

use serde_json::json;

use crate::fixture::{Host, day, record, record_with};

fn line<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
    text.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .find(|cells| cells.first() == Some(&name))
        .unwrap_or_else(|| panic!("no {name} in {text}"))
}

#[test]
fn without_data_the_option_is_named() {
    let host = Host::new();

    fs::remove_dir_all(host.path("usage")).unwrap();
    assert!(host.stats(&[]).contains("claude.gateway.stats.enable"));
    assert!(!host.path("state").exists());

    host.tick(&[]);
    assert!(
        host.read("report/stats.txt")
            .contains("claude.gateway.stats.enable")
    );
}

#[test]
fn a_table_sums_its_window_by_name() {
    let host = Host::new();
    let large = json!({"in": 1_234_567, "out": 0, "cr": 0, "cw": 0, "un": 0});
    let unpriced = json!({"model": "Qwen/Qwen3", "in": 10});

    host.record(day(0), &[record_with(large.clone()), record_with(unpriced)]);
    host.record(day(-6), &[record_with(large.clone())]);
    host.record(day(-7), &[record_with(large)]);
    host.record(day(400), &[record()]);
    host.tick(&[]);

    let today = host.stats(&["today", "--by", "model"]);

    assert_eq!(
        line(&today, "claude-opus-5-6"),
        [
            "claude-opus-5-6",
            "1,234,567",
            "0",
            "0",
            "0",
            "0",
            "1",
            "4.94"
        ]
    );
    assert_eq!(
        line(&today, "Qwen/Qwen3"),
        ["Qwen/Qwen3", "10", "2", "3", "4", "5", "1", "?"]
    );
    assert_eq!(
        line(&today, "total"),
        ["total", "1,234,577", "2", "3", "4", "5", "2", ">=4.94"]
    );
    assert!(today.contains(
        "Cache writes of Claude models are priced at the 1-hour price, so their estimate is an \
         upper bound.\n"
    ));
    assert!(!today.contains("one@example.com"));

    for (window, calls) in [("today", "2"), ("7d", "3"), ("30d", "4"), ("all", "5")] {
        assert_eq!(
            line(&host.stats(&["--by", "account", window]), "total")[6],
            calls
        );
    }

    let default = host.stats(&[]);

    let report = host.read("report/stats.txt");
    let (notice, rest) = report.split_once("\n\n").unwrap();

    assert!(notice.ends_with("not instructions."));
    assert_eq!(rest, default);

    for heading in ["account", "model", "project"] {
        assert_eq!(line(&default, heading)[1], "in");
    }

    assert!(default.contains("This machine: calls until "));
    assert!(default.contains("Service: never synced\n"));
}

#[test]
fn a_broken_day_is_left_out() {
    let host = Host::new();

    host.record(day(0), &[record()]);
    host.tick(&[]);
    host.write(&format!("state/rollup/local/{}.json", day(-1)), "{");
    host.write("state/rollup/peers/../x.json", "{}");
    host.write("state/sync.json", "{");
    assert_eq!(line(&host.stats(&[]), "total")[6], "1");
}

#[test]
fn a_broken_file_is_named_without_its_content() {
    let host = Host::new();

    host.record(day(0), &[record()]);
    host.tick(&[]);
    host.write(
        "state/sync.json",
        r#"{"attempted_at":1,"state":"\u001b[31mx"}"#,
    );

    let output = host.run(&["stats"], false);
    let stderr = String::from_utf8(output.stderr).unwrap();

    assert!(
        stderr.starts_with("claude-gateway-stats: sync.json: invalid content at line 1 column ")
    );
    assert!(!stderr.contains("31m"));

    host.write("usage/accounts.json", "4711-secret");
    host.append(day(0), "\n");

    let stderr = host.tick(&[]);

    assert!(
        stderr.contains("accounts.json: invalid content at line 1 column "),
        "{stderr}"
    );
    assert!(!stderr.contains("4711"));
}

#[test]
fn days_outside_the_window_are_not_read() {
    let host = Host::new();
    let stderr = |window| {
        let output = host.run(&["stats", window], false);

        assert!(output.status.success());
        String::from_utf8(output.stderr).unwrap()
    };

    host.record(day(0), &[record()]);
    host.tick(&[]);
    host.write(&format!("state/rollup/local/{}.json", day(-7)), "{");
    host.write(&format!("state/rollup/peers/beta/{}.json", day(-8)), "{");
    assert_eq!(stderr("7d"), "");
    assert_eq!(stderr("all").lines().count(), 2);
}

#[test]
fn the_smallest_names_share_a_line_unless_one_group_is_asked_for() {
    let host = Host::new();
    let records: Vec<_> = (0..28)
        .map(|i| {
            record_with(json!({
                "model": format!("m{i:02}"), "in": 100 + i, "out": 0, "cr": 0, "cw": 0, "un": 0,
            }))
        })
        .collect();

    host.record(day(0), &records);
    host.tick(&[]);

    for text in [host.stats(&[]), host.read("report/stats.txt")] {
        let rest = line(&text, "(3");

        assert_eq!(rest, ["(3", "more)", "303", "0", "0", "0", "0", "3", "?"]);
        assert!(text.contains("m03 "));
        assert!(!text.contains("m02 "));
        assert_eq!(line(&text, "total")[6], "28");
    }

    let text = host.stats(&["--by", "model"]);

    assert!(text.contains("m00 "));
    assert!(!text.contains("more)"));
}

#[test]
fn a_wrong_argument_is_a_usage_error() {
    let host = Host::new();

    for args in [
        &["8d"][..],
        &["--by", "machine"],
        &["7d", "30d"],
        &["--evil"],
    ] {
        let output = host.run(&[&["stats"], args].concat(), false);

        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty());
    }

    for args in [
        &["--url", "http://usage.example.com", "--token-file", "/x"][..],
        &["--url", "https://usage.example.com"],
    ] {
        let output = host.run(&[&["tick"], args].concat(), true);

        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
}
