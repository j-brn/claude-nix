//! What the answer to a request tells the jail about the directories of the host.

use std::fs;
use std::os::unix::fs::symlink;
use std::thread;
use std::time::Duration;

use serde_json::json;
use test_support::{WAIT, wait_until};

use crate::attended::{OPEN, attended};
use crate::fixture::{Broker, REASON, UNIT, finished, line, reply, request, run};
use crate::grant::{GRANTED, entry};
use crate::job::{RUNNING, job_line, start};

const CMD: &str = "true";

/// A broker where the job `train` runs, without an approval or, when `is_attended`, with the attended
/// approval for `CMD` in `link`, which is free again to become a symlink.
fn probed(is_attended: bool) -> Broker {
    let b = Broker::start();
    let link = b.path("link");

    if is_attended {
        let mut terms = attended(&[entry(CMD, &link, 9)]);

        terms["jobs"] = json!([{ "name": "train", "cmd": CMD, "cwd": link, "runs": 9 }]);
        fs::create_dir(&link).unwrap();
        assert_eq!(b.exchange(&line(terms)), reply(0, GRANTED, ""));
        fs::remove_dir(&link).unwrap();
    }

    b.add("train", &b.root(), RUNNING, b"", Duration::ZERO);
    b
}

/// Leads `link` to `sub` in the root, through `host_dir` beside the root.
fn lead_through(b: &Broker, host_dir: &str) {
    let link = b.root.join("link");

    if link.is_symlink() {
        fs::remove_file(&link).unwrap();
    }

    symlink(b.file(host_dir).join("../root/sub"), &link).unwrap();
}

/// Expects that neither a command nor a job may run in `cwd`, and that both are told the same.
fn refused(b: &Broker, cwd: &str) {
    assert_eq!(
        b.exchange(&request(CMD, cwd)),
        b.unshared("host-run"),
        "{cwd}"
    );

    for name in ["train", "new"] {
        assert_eq!(
            b.exchange(&job_line(start(name, CMD, cwd, REASON))),
            b.unshared("jail-job"),
            "{cwd} {name}"
        );
    }
}

#[test]
fn a_symlink_through_a_host_path_does_not_tell_whether_it_exists() {
    for is_attended in [false, true] {
        let b = probed(is_attended);
        let prompts = b.zenity.prompts().len();

        fs::create_dir(b.root.join("sub")).unwrap();

        for host_dir in ["other", "missing"] {
            lead_through(&b, host_dir);
            refused(&b, &b.path("link"));
        }

        assert_eq!(b.zenity.prompts().len(), prompts);
        assert!(!b.launched());
    }
}

#[test]
fn a_host_path_is_refused_without_an_attempt_to_open_it() {
    for is_attended in [false, true] {
        let b = probed(is_attended);
        let prompts = b.zenity.prompts().len();

        for host_dir in ["other", "missing"] {
            let beside = b.file(host_dir).display().to_string();

            refused(&b, &beside);
            refused(&b, &format!("{beside}/../root"));
            refused(&b, &b.path(&format!("../{host_dir}/../root")));
        }

        // A directory that could not be opened is logged as `cwd-missing`.
        let refusal = format!("{UNIT} invalid reason=cwd-outside cmd=\"{CMD}\"");
        let refusals = || {
            let mut lines = b.log.lines();

            lines.retain(|line| line.contains(" invalid "));
            lines
        };

        assert!(
            wait_until(|| refusals() == vec![refusal.clone(); 18], WAIT),
            "{:?}",
            refusals()
        );
        assert_eq!(b.zenity.prompts().len(), prompts);
        assert!(!b.launched());
    }
}

#[test]
fn an_open_prompt_does_not_tell_whether_a_host_path_exists() {
    let b = probed(true);

    fs::create_dir(b.root.join("sub")).unwrap();
    b.zenity.hold_prompt();
    thread::scope(|s| {
        let asked = s.spawn(|| b.host_run("echo other"));

        assert!(b.zenity.entered());

        for host_dir in ["other", "missing"] {
            lead_through(&b, host_dir);
            assert_eq!(
                b.exchange(&request(CMD, &b.path("link"))),
                reply(125, "", OPEN),
                "{host_dir}"
            );
        }

        b.zenity.set("release", "");
        assert_eq!(asked.join().unwrap(), run(0, "other\n", ""));
    });
}

#[test]
fn commands_and_jobs_start_from_a_shell_that_came_through_a_symlink() {
    let b = Broker::start();
    let (sub, link) = (b.path("sub"), b.path("link"));

    fs::create_dir(&sub).unwrap();
    symlink(&sub, &link).unwrap();

    let ran = b
        .client("pwd -P")
        .current_dir(&link)
        .env("PWD", &link)
        .output()
        .unwrap();

    assert_eq!(finished(ran), run(0, &format!("{sub}\n"), ""));

    let started = b
        .jail_job(&["start", "--name", "train", "--reason", REASON, CMD])
        .current_dir(&link)
        .env("PWD", &link)
        .output()
        .unwrap();

    assert_eq!(finished(started), run(0, "started train\n", ""));
    assert_eq!(b.records()[0].cwd, sub);
}
