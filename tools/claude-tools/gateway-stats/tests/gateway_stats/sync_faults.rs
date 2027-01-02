use std::fs;

use serde_json::json;
use usage_format::{DayName, Sha256Hex};

use crate::fixture::{Host, day, fake_service, record};

const EMPTY_DAY: &str = r#"{"rows":[]}"#;

/// The index for `alpha` in which each of `machines` has each of `days` with `hash`.
fn index(machines: &[&str], days: &[DayName], hash: &str) -> Vec<u8> {
    let days: Vec<String> = days
        .iter()
        .map(|day| format!(r#""{day}":"{hash}""#))
        .collect();
    let days = days.join(",");
    let machines: Vec<String> = machines
        .iter()
        .map(|machine| format!(r#""{machine}":{{"last_push":5,"days":{{{days}}}}}"#))
        .collect();

    format!(
        r#"{{"self":"alpha","machines":{{{}}}}}"#,
        machines.join(",")
    )
    .into_bytes()
}

/// Answers with `index`, and with an empty day for all else, but knows no tasks.
fn empty_days(index: Vec<u8>) -> impl Fn(&str) -> (u16, Vec<u8>) {
    move |request| match request {
        "GET /v1/usage/index" => (200, index.clone()),
        "GET /v1/usage/tasks/index" => (404, Vec::new()),
        _ => (200, EMPTY_DAY.into()),
    }
}

/// The names in the directory of the copies, sorted.
fn peers(host: &Host) -> Vec<String> {
    let mut peers: Vec<String> = fs::read_dir(host.path("state/rollup/peers"))
        .unwrap()
        .map(|peer| peer.unwrap().file_name().into_string().unwrap())
        .collect();

    peers.sort();

    peers
}

/// Records an earlier sync that ended well at the time 5.
fn synced_before(host: &Host, last_push: &serde_json::Value) {
    let record = json!({
        "attempted_at": 5, "succeeded_at": 5, "state": "ok", "refused_days": [],
        "last_push": last_push,
    });

    host.write("state/sync.json", record.to_string());
}

fn good_hash() -> String {
    Sha256Hex::of(EMPTY_DAY.as_bytes()).to_string()
}

#[test]
fn a_broken_index_is_no_answer() {
    let good = index(&["beta"], &[day(0)], &good_hash());
    let evil = String::from_utf8(good.clone())
        .unwrap()
        .replace("beta", "../beta");
    let large = [good.clone(), vec![b' '; 1 << 20]].concat();

    for (status, body) in [
        (500, good.clone()),
        (503, good.clone()),
        (302, good.clone()),
        (404, good),
        (200, b"<html>".to_vec()),
        (200, evil.into_bytes()),
        (200, large),
    ] {
        let host = Host::new();
        let (port, requests) = fake_service(move |_| (status, body.clone()));

        host.record(day(0), &[record()]);
        assert_eq!(host.sync(port, "alpha").lines().count(), 1);
        assert_eq!(host.sync_record()["state"], "unreachable");
        assert_eq!(host.sync_record()["succeeded_at"], json!(null));
        assert!(host.local(day(0)).exists());
        assert!(!host.path("state/rollup/peers").exists());
        assert_eq!(*requests.lock().unwrap(), ["GET /v1/usage/index"]);
    }
}

#[test]
fn only_a_valid_day_that_the_index_describes_is_kept() {
    let evil_hash = Sha256Hex::of(b"[[]]").to_string();

    for (hash, body, state) in [
        ("0".repeat(64), EMPTY_DAY, "ok"),
        (evil_hash, "[[]]", "unreachable"),
    ] {
        let host = Host::new();
        let answer = index(&["beta"], &[day(0)], &hash);
        let (port, _) = fake_service(move |request| match request {
            "GET /v1/usage/index" => (200, answer.clone()),
            "GET /v1/usage/tasks/index" => (404, Vec::new()),
            _ => (200, body.into()),
        });

        assert_eq!(host.sync(port, "alpha").lines().count(), 1);
        assert_eq!(host.sync_record()["state"], state);
        assert_eq!(
            fs::read_dir(host.path("state/rollup/peers/beta"))
                .unwrap()
                .count(),
            0
        );
    }
}

#[test]
fn a_sync_fetches_so_many_days_and_its_own_first() {
    let host = Host::new();
    let days: Vec<DayName> = (0..20).map(|age| day(-age)).collect();
    let answer = index(&["aaa", "alpha", "beta"], &days, &good_hash());
    let (port, requests) = fake_service(empty_days(answer));

    host.sync(port, "alpha");

    let first = requests.lock().unwrap().clone();
    let own = |request: &String| request.contains("/days/alpha/");

    assert_eq!(first.len(), 1 + 40 + 1);
    assert!(first[1..21].iter().all(own));
    assert!(!first[21..].iter().any(own));

    host.sync(port, "alpha");
    assert_eq!(requests.lock().unwrap().len(), 42 + 1 + 20 + 1);
}

#[test]
fn only_so_many_machines_and_no_later_days_are_fetched() {
    let host = Host::new();
    let names: Vec<String> = (0..30).map(|i| format!("m{i:02}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let near = index(&names, &[day(1)], &good_hash());
    let far = index(&["alpha", "m00"], &[day(3)], &good_hash());
    let (port, _) = fake_service(empty_days(near));

    host.sync(port, "alpha");
    assert_eq!(
        fs::read_dir(host.path("state/rollup/peers"))
            .unwrap()
            .count(),
        15
    );
    assert!(host.peer("m00", day(1)).exists());

    let (port, requests) = fake_service(empty_days(far));

    host.sync(port, "alpha");
    assert_eq!(
        *requests.lock().unwrap(),
        ["GET /v1/usage/index", "GET /v1/usage/tasks/index"]
    );
    // The others are no longer in the index, but their copies and last pushes stay.
    assert!(host.peer("m14", day(1)).exists());
    assert!(host.stats(&["all"]).contains("\nm14: last push "));
    assert_eq!(host.sync_record()["last_push"]["m14"], 5);

    let new = index(&["alpha", "m00", "new"], &[day(1)], &good_hash());
    let (port, _) = fake_service(empty_days(new));

    host.sync(port, "alpha");

    let peers = peers(&host);

    assert_eq!(peers.len(), 15);
    assert_eq!([&peers[0], &peers[13], &peers[14]], ["m00", "m13", "new"]);
    assert!(host.peer("new", day(1)).exists());
    assert_eq!(host.sync_record()["last_push"]["m14"], json!(null));
}

#[test]
fn a_service_that_fails_midway_ends_the_sync() {
    let host = Host::new();
    let answer = index(&["alpha"], &[day(-1)], &good_hash());
    let (port, requests) = fake_service(move |request| match request {
        "GET /v1/usage/index" => (200, answer.clone()),
        _ => (503, Vec::new()),
    });

    host.record(day(0), &[record()]);
    host.record(day(-2), &[record()]);
    host.sync(port, "alpha");
    assert_eq!(host.sync_record()["state"], "unreachable");
    assert_eq!(host.sync_record()["refused_days"], json!([]));
    assert_eq!(requests.lock().unwrap().len(), 2);
}

#[test]
fn a_bad_download_does_not_stop_the_good_ones() {
    let other = r#"{"rows":[{"account":"a","model":"m","project":"p","in":1,"out":0,"cr":0,"cw":0,"un":0,"calls":1,"usd_micro":null}]}"#;
    let host = Host::new();
    let days = [day(0), day(-1), day(-2), day(-3)];
    let answer = index(&["beta"], &days, &good_hash());
    let (invalid, changed) = (days[0].to_string(), days[1].to_string());
    let (port, requests) = fake_service(move |request| match request {
        "GET /v1/usage/index" => (200, answer.clone()),
        "GET /v1/usage/tasks/index" => (404, Vec::new()),
        day if day.ends_with(&invalid) => (200, b"[[]]".to_vec()),
        day if day.ends_with(&changed) => (200, other.into()),
        _ => (200, EMPTY_DAY.into()),
    });

    // The name under which the third day is written first.
    fs::create_dir_all(host.peer("beta", days[2]).with_extension("new")).unwrap();
    host.sync(port, "alpha");
    assert_eq!(requests.lock().unwrap().len(), 6);
    assert_eq!(
        days.map(|day| host.peer("beta", day).exists()),
        [false, false, false, true]
    );
}

#[test]
fn a_sync_that_cannot_write_has_not_succeeded() {
    let host = Host::new();
    let answer = index(&["beta"], &[day(0)], &good_hash());
    let (port, _) = fake_service(empty_days(answer));
    let blocked = host.peer("beta", day(0)).with_extension("new");

    synced_before(&host, &json!({}));
    fs::create_dir_all(&blocked).unwrap();
    host.record(day(0), &[record()]);
    assert_eq!(host.sync(port, "alpha").lines().count(), 1);
    assert_eq!(host.sync_record()["state"], "ok");
    assert_eq!(host.sync_record()["succeeded_at"], 5);
    assert!(host.stats(&[]).contains("a local file could not be"));

    fs::remove_dir(blocked).unwrap();
    assert_eq!(host.sync(port, "alpha"), "");
    assert_ne!(host.sync_record()["succeeded_at"], 5);
}

#[test]
fn a_machine_without_a_directory_does_not_stop_the_others() {
    let host = Host::new();
    let answer = index(&["beta", "gamma"], &[day(0)], &good_hash());
    let (port, _) = fake_service(empty_days(answer));

    synced_before(&host, &json!({}));
    host.write("state/rollup/peers/beta", "");
    assert!(host.sync(port, "alpha").contains("the directory of beta"));
    assert!(host.peer("gamma", day(0)).exists());
    assert_eq!(host.sync_record()["state"], "ok");
    assert_eq!(host.sync_record()["succeeded_at"], 5);
}

#[test]
fn the_longest_silent_machine_makes_room() {
    let host = Host::new();
    let old: Vec<String> = (0..15).map(|i| format!("p{i:02}")).collect();
    let pushes: serde_json::Map<_, _> = (0..15)
        .map(|i| (format!("p{i:02}"), json!(100 + (i + 8) % 15)))
        .collect();
    let (port, _) = fake_service(empty_days(index(&["alpha", "new"], &[], "")));

    for name in &old {
        fs::create_dir_all(host.path(&format!("state/rollup/peers/{name}"))).unwrap();
    }

    synced_before(&host, &pushes.into());
    assert_eq!(
        host.sync(port, "alpha"),
        "claude-gateway-stats: sync: removed the copies of p07, which the service no longer has\n"
    );

    let mut left = old;

    left[7] = "new".to_owned();
    left.sort();
    assert_eq!(peers(&host), left);
}

#[test]
fn a_known_machine_goes_before_new_ones() {
    let host = Host::new();
    let mut names: Vec<String> = (0..20).map(|i| format!("m{i:02}")).collect();

    names.push("zzz".to_owned());

    let all: Vec<&str> = names.iter().map(String::as_str).collect();
    let (port, _) = fake_service(empty_days(index(&all, &[], "")));

    fs::create_dir_all(host.path("state/rollup/peers/zzz")).unwrap();
    assert_eq!(host.sync(port, "alpha").lines().count(), 1);
    names.drain(14..20);
    assert_eq!(peers(&host), names);
}
