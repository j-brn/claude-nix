use std::fs;
use std::time::SystemTime;

use serde_json::json;
use usage_format::Int53;

use crate::fixture::{Host, Hub, day, record, record_with, token};

fn now() -> u64 {
    Int53::from(SystemTime::now()).into()
}

#[test]
fn two_hosts_get_each_others_days() {
    let hub = Hub::start(&["alpha", "beta"]);
    let (alpha, beta) = (Host::new(), Host::new());

    alpha.record(day(0), &[record()]);
    alpha.record(day(-1), &[record()]);
    beta.record(day(0), &[record_with(json!({"in": 7}))]);
    assert_eq!(alpha.sync(hub.port, "alpha"), "");
    assert_eq!(beta.sync(hub.port, "beta"), "");
    assert_eq!(alpha.sync(hub.port, "alpha"), "");

    let bytes = |path| fs::read(path).unwrap();

    assert_eq!(
        bytes(beta.peer("alpha", day(0))),
        bytes(alpha.local(day(0)))
    );
    assert_eq!(
        bytes(beta.peer("alpha", day(-1))),
        bytes(alpha.local(day(-1)))
    );
    assert_eq!(bytes(alpha.peer("beta", day(0))), bytes(beta.local(day(0))));
    assert!(!alpha.path("state/rollup/peers/alpha").exists());
    assert!(alpha.read("report/stats.txt").ends_with(&alpha.stats(&[])));

    let text = beta.stats(&[]);
    let total = text.lines().find(|line| line.starts_with("total")).unwrap();

    assert_eq!(total.split_whitespace().nth(6), Some("3"));
    assert!(text.contains("alpha: last push 2"));
    assert!(text.contains("Service: last synced 2"));

    let record = alpha.sync_record();

    assert_eq!(record["state"], "ok");
    assert_eq!(record["attempted_at"], record["succeeded_at"]);
    assert_eq!(record["refused_days"], json!([]));
    assert!(record["last_push"]["beta"].is_u64());
    assert!(record["last_push"]["alpha"].is_u64());
}

#[test]
fn an_equal_day_is_not_sent_again() {
    let hub = Hub::start(&["alpha"]);
    let host = Host::new();
    let stored = |hub: &Hub| {
        let file = fs::metadata(hub.day("alpha", day(0))).unwrap();

        file.modified().unwrap()
    };

    host.record(day(0), &[record()]);
    host.sync(hub.port, "alpha");

    let first = stored(&hub);

    host.sync(hub.port, "alpha");
    assert_eq!(stored(&hub), first);

    host.record(day(0), &[record()]);
    host.sync(hub.port, "alpha");
    assert_ne!(stored(&hub), first);
}

#[test]
fn a_service_that_lost_its_days_gets_them_again() {
    let host = Host::new();

    host.record(day(0), &[record()]);
    host.sync(Hub::start(&["alpha"]).port, "alpha");

    let empty = Hub::start(&["alpha"]);

    host.sync(empty.port, "alpha");
    assert_eq!(
        fs::read(empty.day("alpha", day(0))).unwrap(),
        fs::read(host.local(day(0))).unwrap()
    );
}

#[test]
fn a_new_host_gets_its_own_days_back() {
    let hub = Hub::start(&["alpha"]);
    let (old, new) = (Host::new(), Host::new());

    old.record(day(-1), &[record()]);
    old.sync(hub.port, "alpha");
    new.record(day(0), &[record()]);
    new.sync(hub.port, "alpha");

    let kept = fs::read(old.local(day(-1))).unwrap();

    assert_eq!(fs::read(new.local(day(-1))).unwrap(), kept);
    assert!(hub.day("alpha", day(0)).exists());
}

#[test]
fn records_that_say_nothing_do_not_replace_the_day_of_the_service() {
    for lines in ["", "{\n"] {
        let hub = Hub::start(&["alpha"]);
        let (old, new) = (Host::new(), Host::new());

        old.record(day(0), &[record()]);
        old.sync(hub.port, "alpha");

        let kept = fs::read(old.local(day(0))).unwrap();

        new.append(day(0), lines);

        for _ in 0..2 {
            new.sync(hub.port, "alpha");
            assert_eq!(fs::read(new.local(day(0))).unwrap(), kept);
            assert_eq!(fs::read(hub.day("alpha", day(0))).unwrap(), kept);
        }

        assert!(new.stats(&[]).contains("This machine: no recent calls\n"));
        new.record(day(0), &[record()]);
        new.sync(hub.port, "alpha");
        new.record(day(0), &[record()]);
        assert!(new.stats(&[]).contains("This machine: calls until 2"));
    }
}

#[test]
fn a_refused_day_does_not_stop_the_others() {
    let hub = Hub::start(&["alpha"]);
    let host = Host::new();

    for i in 0..45 {
        host.record(day(100 + i), &[record()]);
    }

    host.record(day(0), &[record()]);
    host.sync(hub.port, "alpha");
    assert!(!hub.day("alpha", day(0)).exists());

    let stderr = host.sync(hub.port, "alpha");
    let refused = host.sync_record();

    assert!(hub.day("alpha", day(0)).exists());
    assert_eq!(stderr.lines().count(), 1);
    assert_eq!(refused["state"], "ok");
    assert_eq!(refused["refused_days"].as_array().unwrap().len(), 45);

    let newest = [144, 143, 142, 141, 140].map(|i| day(i).to_string());

    assert!(host.stats(&[]).contains(&format!(
        "refused days: {} and 40 more\n",
        newest.join(", ")
    )));

    // One that cannot be read is no reason to forget that it was refused.
    fs::remove_file(host.raw(day(100))).unwrap();
    fs::remove_file(host.local(day(100))).unwrap();
    fs::create_dir(host.local(day(100))).unwrap();
    host.record(day(-1), &[record()]);
    host.sync(hub.port, "alpha");
    assert!(hub.day("alpha", day(-1)).exists());
    assert_eq!(host.sync_record()["state"], "ok");
    assert_eq!(host.sync_record()["refused_days"], refused["refused_days"]);
}

#[test]
fn a_service_that_is_down_leaves_the_last_copies() {
    let mut hub = Hub::start(&["alpha", "beta"]);
    let (alpha, beta) = (Host::new(), Host::new());

    alpha.record(day(0), &[record()]);
    beta.record(day(0), &[record()]);
    beta.sync(hub.port, "beta");
    alpha.sync(hub.port, "alpha");

    let before = alpha.sync_record();

    hub.stop();
    assert_eq!(alpha.sync(hub.port, "alpha").lines().count(), 1);

    let after = alpha.sync_record();

    assert_eq!(after["state"], "unreachable");
    assert_eq!(after["succeeded_at"], before["succeeded_at"]);
    assert_eq!(after["last_push"], before["last_push"]);

    let text = alpha.stats(&[]);

    assert!(text.contains("beta: last push 2"));
    assert!(text.contains(": the service is unreachable\n"));
}

#[test]
fn a_token_that_is_missing_malformed_or_unknown_is_told_apart() {
    let hub = Hub::start(&["alpha"]);
    let host = Host::new();
    let url = format!("http://127.0.0.1:{}", hub.port);
    let file = host.path("token");
    let args = ["--url", &url, "--token-file", file.to_str().unwrap()];

    host.record(day(0), &[record()]);

    let state = |host: &Host| host.sync_record()["state"].clone();

    assert!(host.tick(&args).contains("missing"));
    assert_eq!(state(&host), "no-token");
    assert!(host.local(day(0)).exists());

    for bad in ["", "\n", "two words", "a\nb", "x\r\n", "x\n\n", "\u{e9}"] {
        host.write("token", bad);
        assert_eq!(
            host.tick(&args),
            "claude-gateway-stats: sync: the token file is malformed\n"
        );
        assert_eq!(state(&host), "no-token", "{bad:?}");
    }

    assert!(!hub.day("alpha", day(0)).exists());
    host.sync(hub.port, "unknown");
    assert_eq!(state(&host), "refused");
    assert!(host.stats(&[]).contains("the service refused the token"));

    host.write("token", token("alpha"));
    host.tick(&args);
    assert_eq!(state(&host), "ok");
}

#[test]
fn the_limits_arrive_under_the_labels_of_their_accounts() {
    let hub = Hub::start(&["alpha"]);
    let host = Host::new();
    let limit =
        |name: &str, percent: f64| json!({"name": name, "percent": percent, "resets_at": null});
    let many: Vec<_> = (0..30).map(|i| limit(&format!("limit {i}"), 1.0)).collect();
    let report = |fetched_at| {
        json!({"fetched_at": fetched_at, "accounts": [
            {"stem": "one", "limits": [limit("5-hour", 11.5), limit("5-hour", 13.0), limit("weekly/x", 5000.0)]},
            {"stem": "gone", "limits": many},
        ]})
        .to_string()
    };
    for bad in [report(now() - 1300), "4711-secret".to_owned()] {
        host.write("usage/limits.json", bad);
        assert!(!host.sync(hub.port, "alpha").contains("4711"));
        assert!(!hub.limits("alpha").exists());
    }

    host.write("usage/limits.json", report(now() - 1000));
    assert_eq!(host.sync(hub.port, "alpha"), "");

    let text = fs::read_to_string(hub.limits("alpha")).unwrap();

    assert!(text.contains(r#""account":"one@example.com","limits":[{"name":"5-hour","percent":12,"resets_at":null},{"name":"weekly_x","percent":1000,"resets_at":null}]"#));
    assert!(text.contains(r#""account":"gone""#));
}
