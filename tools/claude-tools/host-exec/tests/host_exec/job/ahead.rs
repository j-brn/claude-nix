//! Job starts that the user approved ahead.

use std::fs;
use std::os::unix::fs::symlink;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use test_support::{WAIT, bash, wait_until};

use super::{DAY, RUNNING, job_line, start};
use crate::attended::attended;
use crate::fixture::{Broker, REASON, UNIT, line, reply, run};
use crate::grant::{GRANTED, NOT_GRANTED, entry, grant, revoke};
use crate::prompt::quoted;

const CMD: &str = "python train.py";
const DENIED: &str = "jail-job: denied or not answered in time\n";
const ENDED: &str = "failed failed 1 143";

fn job(name: &str, cmd: &str, cwd: &str, runs: u32) -> Value {
    json!({ "name": name, "cmd": cmd, "cwd": cwd, "runs": runs })
}

fn with_jobs(mut request: Value, jobs: &[Value]) -> Value {
    request["jobs"] = json!(jobs);
    request
}

type Answer = fn(&Broker) -> String;

/// What an unlisted start gets in each mode when the user says no to every prompt, and what one gets
/// whose directory is not named by its real path.
fn modes() -> [(Value, String, Answer); 2] {
    fn refused() -> String {
        NOT_GRANTED.replace("host-run", "jail-job")
    }

    [
        (attended(&[]), DENIED.into(), |b| b.unshared("jail-job").2),
        (grant(&[]), refused(), |_| refused()),
    ]
}

/// A broker whose user approved `jobs` as `request` says and refuses everything after that.
fn approved(request: Value, jobs: &[Value], setup: impl FnOnce(&Broker)) -> Broker {
    let b = Broker::start();

    setup(&b);
    b.approve_jobs(request, jobs);
    b.zenity.set("answer", "1");

    b
}

impl Broker {
    fn approve_jobs(&self, request: Value, jobs: &[Value]) {
        // The placeholder stands for the root, which only the broker knows.
        let jobs: Vec<Value> = jobs
            .iter()
            .cloned()
            .map(|mut job| {
                job["cwd"] = json!(job["cwd"].as_str().unwrap().replace("ROOT", &self.root()));
                job
            })
            .collect();

        assert_eq!(
            self.exchange(&line(with_jobs(request, &jobs))),
            reply(0, GRANTED, "")
        );
    }

    fn end_jobs(&self) {
        for record in self.records() {
            self.set_state(&record.id, ENDED);
        }
    }
}

#[test]
fn a_listed_job_starts_without_a_prompt_until_its_starts_are_spent() {
    for (request, unlisted, _) in modes() {
        let b = approved(request, &[job("train", CMD, "ROOT", 2)], |_| {});

        for left in [1, 0] {
            assert_eq!(b.start_job("train"), run(0, "started train\n", ""));
            assert!(b.log.logged(&format!(
                "{UNIT} granted job=train left={left} cwd=\"{}\" cmd=\"{CMD}\" reason=\"{REASON}\"",
                b.root()
            )));
            b.end_jobs();
        }

        assert_eq!(b.zenity.prompts().len(), 1);
        assert_eq!(b.start_job("train"), run(125, "", &unlisted));
        assert_eq!(b.records().len(), 2);

        let record = &b.records()[0];

        assert_eq!(
            (&*record.name, &*record.cmd, &*record.cwd, &*record.reason),
            ("train", CMD, &*b.root(), REASON)
        );
    }
}

#[test]
fn only_the_exact_name_command_and_directory_match() {
    for (request, unlisted, misnamed) in modes() {
        let b = approved(request, &[job("train", CMD, "ROOT", 1)], |b| {
            fs::create_dir(b.root.join("sub")).unwrap();
        });
        let root = b.root();
        let misnamed = misnamed(&b);

        for (name, cmd, cwd, answer) in [
            ("train2", CMD, &*root, &unlisted),
            ("train", "python train.pz", &root, &unlisted),
            ("train", "python train.py ", &root, &unlisted),
            ("train", CMD, &b.path("sub"), &unlisted),
            ("train", CMD, &format!("{root}/"), &misnamed),
        ] {
            let (code, _, err) = b.exchange(&job_line(start(name, cmd, cwd, REASON)));

            assert_eq!((code, &err), (Some(125), answer), "{name} {cmd} {cwd}");
        }

        assert!(!b.launched());
        assert_eq!(b.start_job("train"), run(0, "started train\n", ""));
    }
}

#[test]
fn a_taken_name_spends_no_start() {
    for (request, ..) in modes() {
        let b = approved(request, &[job("train", CMD, "ROOT", 1)], |_| {});
        let id = b.add("train", &b.root(), RUNNING, b"", Duration::ZERO);

        assert_eq!(
            b.start_job("train"),
            run(
                125,
                "",
                "jail-job: a job named train still runs in this repository; take another name or \
                 stop it\n"
            )
        );
        b.set_state(&id, ENDED);
        assert_eq!(b.start_job("train"), run(0, "started train\n", ""));
        assert_eq!(b.zenity.prompts().len(), 1);
    }
}

#[test]
fn an_unlisted_job_does_not_tell_whether_a_host_path_exists() {
    let answers = |b: &Broker, expected: &str| {
        for cwd in ["/", "/missing", &b.root(), &b.path("missing")] {
            assert_eq!(
                b.exchange(&job_line(start("other", CMD, cwd, REASON))),
                reply(125, "", expected),
                "{cwd}"
            );
        }
    };
    // A command of the same text in the same directory allows no job.
    let listed = |request: fn(&[Value]) -> Value| {
        let b = Broker::start();

        b.approve_jobs(
            request(&[entry(CMD, &b.root(), 1)]),
            &[job("train", CMD, "ROOT", 1)],
        );
        b
    };

    answers(&listed(grant), &NOT_GRANTED.replace("host-run", "jail-job"));

    let b = listed(attended);

    b.zenity.hold_prompt();
    thread::scope(|s| {
        let asked = s.spawn(|| b.host_run("true"));

        assert!(b.zenity.entered());
        answers(&b, "jail-job: refused, another host prompt is open\n");
        assert_eq!(b.start_job("train"), run(0, "started train\n", ""));
        b.zenity.set("release", "");
        asked.join().unwrap();
    });
}

#[test]
fn a_listed_directory_led_elsewhere_does_not_tell_whether_a_host_path_exists() {
    let jobs = [job("train", CMD, "ROOT/sub", 1)];
    let setup = |b: &Broker| fs::create_dir(b.root.join("sub")).unwrap();
    let probes = |b: &Broker| {
        let sub = b.path("sub");
        let answers = ["/etc", "/missing"]
            .into_iter()
            .flat_map(|dir| [dir.to_owned(), format!("{dir}/..{}", b.root())])
            .map(|target| {
                fs::remove_dir(&sub).unwrap();
                symlink(target, &sub).unwrap();

                let answer = b.exchange(&job_line(start("train", CMD, &sub, REASON)));

                fs::remove_file(&sub).unwrap();
                fs::create_dir(&sub).unwrap();
                answer
            });

        answers.collect::<Vec<_>>()
    };
    let starts = |b: &Broker| {
        let raw = job_line(start("train", CMD, &b.path("sub"), REASON));

        assert!(!b.launched());
        assert_eq!(b.exchange(&raw), reply(0, "started train\n", ""));
    };

    let b = approved(grant(&[]), &jobs, setup);
    let refused = NOT_GRANTED.replace("host-run", "jail-job");

    assert_eq!(probes(&b), vec![reply(125, "", &refused); 4]);
    starts(&b);
    assert_eq!(b.zenity.prompts().len(), 1);

    let b = approved(attended(&[]), &jobs, setup);

    // Without an open prompt a start is answered as without an approval.
    assert_eq!(probes(&b), vec![b.unshared("jail-job"); 4]);

    b.zenity.hold_prompt();
    thread::scope(|s| {
        let asked = s.spawn(|| b.host_run("true"));

        assert!(b.zenity.entered());
        assert_eq!(
            probes(&b),
            vec![reply(125, "", "jail-job: refused, another host prompt is open\n"); 4]
        );
        starts(&b);
        b.zenity.set("release", "");
        asked.join().unwrap();
    });
}

#[test]
fn a_changed_git_or_directory_is_not_what_was_approved() {
    for (request, unlisted, misnamed) in modes() {
        for git in [true, false] {
            let b = approved(request.clone(), &[job("train", CMD, "ROOT", 1)], |b| {
                if git {
                    fs::create_dir(b.root.join(".git")).unwrap();
                }
            });
            let path = b.root.join(".git");

            if git {
                fs::remove_dir(&path).unwrap();
            } else {
                fs::create_dir(&path).unwrap();
            }

            assert_eq!(b.start_job("train"), run(125, "", &unlisted));

            if git {
                fs::create_dir(&path).unwrap();
            } else {
                fs::remove_dir(&path).unwrap();
            }

            assert_eq!(b.start_job("train"), run(0, "started train\n", ""));
            assert_eq!(b.records()[0].git, git);
        }

        let b = approved(request, &[job("train", CMD, "ROOT/sub", 1)], |b| {
            fs::create_dir(b.root.join("sub")).unwrap();
        });
        let sub = b.path("sub");
        let raw = job_line(start("train", CMD, &sub, REASON));

        fs::remove_dir(&sub).unwrap();
        symlink(&b.root, &sub).unwrap();
        assert_eq!(b.exchange(&raw), reply(125, "", &misnamed(&b)));
        assert!(!b.launched());
        fs::remove_file(&sub).unwrap();
        fs::create_dir(&sub).unwrap();
        assert_eq!(b.exchange(&raw), reply(0, "started train\n", ""));
    }
}

/// Starts the listed job while `change` runs between the check of its name and the start, and expects
/// that it starts nothing and gets `answer`.
fn changed_during_the_start(b: &Broker, change: impl FnOnce(), answer: &str) {
    let (held, go) = (b.file("held"), b.file("go"));

    // The name is checked only against a job that exists. Just the first check waits.
    b.add("train", &b.root(), ENDED, b"", DAY);
    fs::write(
        b.file("show"),
        format!(
            "if mkdir '{}' 2> /dev/null; then until [[ -e '{}' ]]; do sleep 0.05; done; fi\n",
            held.display(),
            go.display()
        ),
    )
    .unwrap();

    thread::scope(|s| {
        let started = s.spawn(|| b.start_job("train"));

        assert!(wait_until(|| held.exists(), WAIT));
        change();

        let records = b.records().len();

        fs::write(&go, "").unwrap();
        assert_eq!(started.join().unwrap(), run(125, "", answer));
        assert_eq!(b.records().len(), records);
    });
}

#[test]
fn a_grant_that_ends_or_changes_during_the_check_of_the_name_starts_nothing() {
    let jobs = [job("train", CMD, "ROOT", 1)];
    let replace = |b: &Broker, request: &Value, jobs: &[Value]| {
        b.zenity.set("answer", "0");
        b.approve_jobs(request.clone(), jobs);
        b.zenity.set("answer", "1");
    };

    for (request, unlisted, _) in modes() {
        let b = approved(request.clone(), &jobs, |_| {});
        let revoked = || assert_eq!(b.exchange(&line(revoke())), reply(0, "revoked\n", ""));

        changed_during_the_start(&b, revoked, DENIED);
        assert!(!b.launched());

        let b = approved(attended(&[]), &jobs, |_| {});
        let other = [job("other", CMD, "ROOT", 1)];

        changed_during_the_start(&b, || replace(&b, &request, &other), &unlisted);
        assert!(!b.launched());

        let b = approved(request, &jobs, |_| {});
        let spent = || {
            assert_eq!(b.start_job("train"), run(0, "started train\n", ""));
            b.end_jobs();
        };

        changed_during_the_start(&b, spent, &unlisted);
    }
}

#[test]
fn a_new_grant_with_another_git_does_not_allow_a_start_that_was_matched_before() {
    for (request, unlisted, _) in modes() {
        let jobs = [job("train", CMD, "ROOT", 1)];
        let git = |b: &Broker| b.root.join(".git");
        let b = approved(attended(&[]), &jobs, |b| fs::create_dir(git(b)).unwrap());
        let replaced = || {
            fs::remove_dir(git(&b)).unwrap();
            b.zenity.set("answer", "0");
            b.approve_jobs(request, &jobs);
            b.zenity.set("answer", "1");
        };

        changed_during_the_start(&b, replaced, &unlisted);
        assert!(!b.launched());
        // The new approval has lost no start.
        assert_eq!(b.start_job("train"), run(0, "started train\n", ""));
        assert!(!b.records()[0].git);
    }
}

#[test]
fn a_revoke_does_not_wait_for_an_approved_start() {
    let b = approved(attended(&[]), &[job("train", CMD, "ROOT", 2)], |_| {});
    let go = b.file("go");

    fs::write(
        b.file("launch"),
        format!("until [[ -e '{}' ]]; do sleep 0.05; done\n", go.display()),
    )
    .unwrap();
    thread::scope(|s| {
        let started = s.spawn(|| b.start_job("train"));

        assert!(wait_until(|| b.launched(), WAIT));
        assert_eq!(b.exchange(&line(revoke())), reply(0, "revoked\n", ""));
        assert!(b.log.logged(&format!("{UNIT} revoked left=1")));
        fs::write(&go, "").unwrap();
        assert_eq!(started.join().unwrap(), run(0, "started train\n", ""));
    });
    b.end_jobs();
    assert_eq!(b.start_job("train"), run(125, "", DENIED));
}

#[test]
fn job_entries_beyond_the_limits_are_refused_without_a_prompt() {
    let b = Broker::start();
    let root = b.root();
    let one = || job("train", CMD, &root, 1);
    let many = |count: usize| -> Vec<Value> {
        (0..count)
            .map(|i| job(&format!("job-{i}"), CMD, &root, 9))
            .collect()
    };
    let mut extra = one();

    extra["reason"] = json!(REASON);

    for (jobs, reason) in [
        (many(5), "bad-grant"),
        (vec![job("train", CMD, &root, 0)], "bad-grant"),
        (vec![job("train", CMD, &root, 10)], "bad-grant"),
        (vec![one(), job("train", "true", &root, 1)], "bad-grant"),
        (vec![job("Train", CMD, &root, 1)], "bad-name"),
        (vec![job("train", "", &root, 1)], "length"),
        (vec![job("train", CMD, "/", 1)], "cwd-outside"),
        (vec![job("train", CMD, "/missing", 1)], "cwd-outside"),
        (vec![extra], "json"),
    ] {
        let request = with_jobs(attended(&[]), &jobs);

        assert_eq!(b.exchange(&line(request)).0, Some(125), "{jobs:?}");
        assert!(
            wait_until(
                || b.log.lines().last().is_some_and(
                    |last| last.starts_with(&format!("{UNIT} invalid reason={reason} "))
                ),
                5
            ),
            "{jobs:?} {:?}",
            b.log.lines()
        );
    }

    assert!(b.zenity.prompts().is_empty());

    let meta = Broker::spawn(&bash(), |_, command| {
        command.args(["--meta", "t"]);
    });

    for mode in [attended(&[]), grant(&[])] {
        assert_eq!(
            meta.exchange(&line(with_jobs(
                mode,
                &[job("train", CMD, &meta.root(), 1)]
            ))),
            reply(
                125,
                "",
                "host-run: the meta orchestrator of a task has no jobs\n"
            )
        );
    }

    assert!(meta.zenity.prompts().is_empty());
}

#[test]
fn four_jobs_can_be_approved_in_a_terminal() {
    let b = Broker::start_in_terminal(true);
    let jobs: Vec<Value> = (0..4)
        .map(|i| job(&format!("job-{i}"), CMD, "ROOT", 9))
        .collect();

    thread::scope(|s| {
        let request = s.spawn(|| b.approve_jobs(attended(&[]), &jobs));
        let question = b.tmux.answer("allow");

        request.join().unwrap();

        for i in 0..4 {
            assert!(question[4].contains(&format!("Job {} of 4, runs: 9\n", i + 1)));
            assert!(question[4].contains(&format!("Job:\n» job-{i}\n")));
        }
    });
}

#[test]
fn the_prompt_shows_for_each_job_what_its_own_prompt_would() {
    for git in [true, false] {
        let b = Broker::spawn(&bash(), |base, command| {
            command.env("HOME", base).env("CLAUDE_GPU", "1");
        });

        fs::create_dir(b.root.join("src")).unwrap();

        if git {
            fs::create_dir(b.root.join(".git")).unwrap();
        }

        b.approve_jobs(
            attended(&[entry("echo a", &b.root(), 1)]),
            &[job("train", CMD, "ROOT/src", 3)],
        );

        let prompt = b.zenity.prompts().pop().unwrap();
        let blocks: Vec<&str> = prompt.split("\n\n").collect();
        let (warning, except) = if git {
            ("", ", except the repository's .git")
        } else {
            (
                "The directory has no .git, and the job can create one, which git on the host \
                 would follow. ",
                "",
            )
        };
        let (place, rights) = blocks[2].split_once("GPU: yes\n").unwrap();

        assert!(
            blocks[0].replace('\n', " ").ends_with(
                " (sudo = root, no password) and to start these jobs, which outlive the session, \
                 without asking again, for 1 h 0 min after you approve:"
            ),
            "{prompt}"
        );
        assert_eq!(
            place,
            format!(
                "Job 1 of 1, runs: 3\n» {CMD}\nJob:\n» train\nRepository:\n{}\n\
                 Directory in the repository:\n» src\n",
                quoted(&b.root())
            )
        );
        assert_eq!(
            rights.replace('\n', " "),
            format!(
                "{warning}The job has the network and docker, and can write to these \
                 paths{except}: ~/root, ~/.cache/claude-jail, ~/data."
            )
        );
        assert_eq!(blocks.last(), Some(&"Everything else still asks."));
        assert!(
            b.zenity
                .args()
                .contains(&"--title=Claude approval ahead".into())
        );
    }

    let b = approved(attended(&[]), &[job("train", CMD, "ROOT", 1)], |_| {});

    assert!(b.zenity.prompts()[0].replace('\n', " ").starts_with(&format!(
        "Claude jail {UNIT} asks to start these jobs, which outlive the session, without asking \
         again, for 1 h 0 min after you approve: "
    )));
}
