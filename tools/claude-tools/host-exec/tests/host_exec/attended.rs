//! Approvals ahead for a user who is at the machine.

use std::fs;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use test_support::wait_until;

use crate::fixture::{Broker, DENIED, REASON, UNIT, line, reply, request, run};
use crate::grant::{GRANTED, NOT_GRANTED, entry, grant, revoke};

pub(crate) const OPEN: &str = "host-run: refused, another host prompt is open\n";

pub(crate) fn attended(commands: &[Value]) -> Value {
    let mut request = grant(commands);

    request["mode"] = json!("attended");
    request
}

impl Broker {
    fn approve(&self, commands: &[Value]) {
        assert_eq!(
            self.exchange(&line(attended(commands))),
            reply(0, GRANTED, "")
        );
    }
}

#[test]
fn what_is_not_listed_or_used_up_prompts() {
    let b = Broker::start();
    let root = b.root();

    b.approve(&[entry("echo a", &root, 1)]);
    assert_eq!(b.host_run("echo a"), run(0, "a\n", ""));
    assert_eq!(b.zenity.prompts().len(), 1);
    assert!(b.log.logged(&format!(
        "{UNIT} allowed grant mode=attended minutes=60 commands=1 jobs=0 reason=\"{REASON}\""
    )));

    assert_eq!(b.host_run("echo a"), run(0, "a\n", ""));
    assert_eq!(b.host_run("echo b"), run(0, "b\n", ""));
    assert_eq!(b.start_job("train"), run(0, "started train\n", ""));
    assert_eq!(b.zenity.prompts().len(), 4);
    b.zenity.set("answer", "1");
    assert_eq!(b.host_run("echo a"), run(125, "", DENIED));
}

// The shortest grant lasts a minute.
#[test]
fn what_is_listed_prompts_after_the_deadline() {
    let b = Broker::start();
    let mut request = attended(&[entry("true", &b.root(), 9)]);

    request["minutes"] = json!(1);
    request["jobs"] = json!([
        { "name": "train", "cmd": "python train.py", "cwd": b.root(), "runs": 9 }
    ]);
    assert_eq!(b.exchange(&line(request)).0, Some(0));
    assert_eq!(b.host_run("true"), run(0, "", ""));
    assert_eq!(b.zenity.prompts().len(), 1);
    thread::sleep(Duration::from_secs(61));
    assert_eq!(b.host_run("true"), run(0, "", ""));
    assert_eq!(b.start_job("train"), run(0, "started train\n", ""));
    assert_eq!(b.zenity.prompts().len(), 3);
}

#[test]
fn an_open_prompt_stops_only_what_is_not_listed() {
    let b = Broker::start();
    let sub = b.path("sub");

    fs::create_dir(&sub).unwrap();
    b.approve(&[entry("echo a", &b.root(), 1), entry("echo c", &sub, 1)]);
    b.zenity.hold_prompt();

    thread::scope(|s| {
        let asked = s.spawn(|| b.host_run("echo b"));

        assert!(b.zenity.entered());
        assert_eq!(b.host_run("echo a"), run(0, "a\n", ""));

        for cwd in [&*b.root(), "/", "/missing"] {
            assert_eq!(
                b.exchange(&request("echo a", cwd)),
                reply(125, "", OPEN),
                "{cwd}"
            );
        }

        // Listed, but no longer there.
        fs::remove_dir(&sub).unwrap();
        assert_eq!(b.exchange(&request("echo c", &sub)), reply(125, "", OPEN));
        b.zenity.set("release", "");
        assert_eq!(asked.join().unwrap(), run(0, "b\n", ""));
    });
}

#[test]
fn a_new_request_replaces_the_list_only_after_a_yes() {
    let b = Broker::start();
    let root = b.root();

    b.approve(&[entry("echo a", &root, 9)]);
    b.zenity.set("answer", "1");
    assert_eq!(
        b.exchange(&line(attended(&[entry("echo b", &root, 1)]))),
        reply(125, "", DENIED)
    );
    assert_eq!(b.host_run("echo a"), run(0, "a\n", ""));
    assert_eq!(b.host_run("echo b"), run(125, "", DENIED));

    b.zenity.set("answer", "0");
    b.approve(&[entry("echo b", &root, 1)]);
    b.zenity.set("answer", "1");
    assert_eq!(b.host_run("echo b"), run(0, "b\n", ""));
    assert_eq!(b.host_run("echo a"), run(125, "", DENIED));
}

#[test]
fn a_revoke_during_the_request_for_a_new_list_leaves_neither() {
    let b = Broker::start();
    let root = b.root();

    b.approve(&[entry("echo a", &root, 9)]);
    b.zenity.hold_prompt();
    thread::scope(|s| {
        let asked = s.spawn(|| b.exchange(&line(attended(&[entry("echo b", &root, 1)]))));

        assert!(b.zenity.entered());
        assert_eq!(b.exchange(&line(revoke())), reply(0, "revoked\n", ""));
        b.zenity.set("release", "");

        let (code, _, err) = asked.join().unwrap();

        assert_eq!(code, Some(125));
        assert!(
            err.contains("a revoke or another grant came first"),
            "{err}"
        );
    });
    b.zenity.set("answer", "1");
    assert_eq!(b.host_run("echo a"), run(125, "", DENIED));
    assert_eq!(b.host_run("echo b"), run(125, "", DENIED));
}

#[test]
fn a_user_who_leaves_replaces_the_list_and_one_who_is_away_keeps_theirs() {
    let b = Broker::start();
    let root = b.root();

    b.approve(&[entry("echo a", &root, 9)]);
    b.grant(&[]);
    assert_eq!(b.host_run("echo a"), run(125, "", NOT_GRANTED));

    for commands in [&[entry("echo a", &root, 1)][..], &[]] {
        assert_eq!(
            b.exchange(&line(attended(commands))),
            reply(
                125,
                "",
                "host-run: there is an away grant already; revoke it first\n"
            )
        );
    }

    assert_eq!(b.host_run("echo a"), run(125, "", NOT_GRANTED));
    assert_eq!(b.zenity.prompts().len(), 1);
    assert!(wait_until(
        || b.log.logged(&format!("{UNIT} refused reason=grant-exists")),
        5
    ));
}
