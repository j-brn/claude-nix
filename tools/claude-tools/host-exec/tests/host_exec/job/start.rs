use std::fs::{self, File, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use host_service::job::{self, Record};
use nix::fcntl::{Flock, FlockArg};
use serde_json::json;
use test_support::{WAIT, bash, wait_until};

use super::{DAY, RUNNING, job_line, longest, start};
use crate::fixture::{Broker, REASON, UNIT, finished, reply, run};
use crate::prompt::{blocks, forging_roots, quoted, quoted_list, shown_root};

#[test]
fn an_approved_job_is_recorded_and_launched() {
    let b = Broker::spawn(&bash(), |_, command| {
        command.env("CLAUDE_GPU", "1");
    });

    fs::create_dir(b.root.join("src")).unwrap();

    let started = finished(
        b.jail_job(&[
            "start",
            "--name",
            "train",
            "--reason",
            REASON,
            "python \"$X\"",
        ])
        .current_dir(b.root.join("src"))
        .output()
        .unwrap(),
    );

    assert_eq!(started, run(0, "started train\n", ""));

    let records = b.records();
    let root = fs::metadata(&b.root).unwrap();
    let [record] = records.as_slice() else {
        panic!("{records:?}")
    };

    assert_eq!(
        *record,
        Record {
            id: format!("{}-{}", record.started, b.server.child.id()),
            name: "train".into(),
            root: b.root(),
            dev: root.dev(),
            ino: root.ino(),
            git: false,
            cwd: b.path("src"),
            cmd: "python \"$X\"".into(),
            reason: REASON.into(),
            gpu: true,
            started: record.started,
        }
    );

    let dir = job::dir(&b.home(), &record.id);
    let mode = |path: PathBuf| fs::metadata(path).unwrap().mode() & 0o777;

    assert_eq!(mode(b.home().join(job::ROOT)), 0o700);
    assert_eq!(mode(dir.clone()), 0o700);
    assert_eq!(mode(dir.join(job::RECORD)), 0o600);
    assert_eq!(mode(dir.join(job::LOG)), 0o600);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    assert_eq!(
        fs::read_to_string(b.file("launcher.argv")).unwrap(),
        format!(
            "job\n{}\n{}\n",
            b.file("config.json").display(),
            dir.display()
        )
    );

    assert!(
        b.log
            .last_log(&format!("{UNIT} job-start job=train id={}", record.id))
    );
    assert_eq!(
        b.log.lines()[0],
        format!(
            "{UNIT} allowed job=train cwd=\"{}\" cmd=\"python \\\"$X\\\"\" reason=\"{REASON}\"",
            b.path("src")
        )
    );
}

#[test]
fn the_launcher_gets_the_sessions_values_only_for_what_it_passes_on() {
    let session = [
        "TMUX",
        "TMUX_PANE",
        "CLAUDE_JAIL_TMUX",
        "CLAUDE_TASK_DIR",
        "CLAUDE_BIND_RW",
        "CLAUDE_HANDOFF_DIR",
        "CLAUDE_UNLOCK_PIPE",
    ];
    let mut path = String::new();
    let b = Broker::spawn(&bash(), |base, command| {
        // A host command would get neither this PATH entry nor this PYTHONPATH.
        path = format!(
            "{}/root/bin:{}",
            base.display(),
            std::env::var("PATH").unwrap()
        );
        command
            .envs(session.map(|name| (name, "/x")))
            .env("PATH", &path)
            .env("CLAUDE_GPU", "0")
            .env("PYTHONPATH", "./lib")
            .env("PERL5LIB", "./lib");
    });

    assert_eq!(b.start_job("train"), run(0, "started train\n", ""));

    let env = fs::read_to_string(b.file("launcher.env")).unwrap();
    let env: Vec<&str> = env.split('\0').collect();

    for var in [
        &format!("PATH={path}"),
        "CLAUDE_GPU=0",
        "PYTHONPATH=./lib",
        "PWD=/",
    ] {
        assert!(env.contains(&var), "{var}: {env:?}");
    }

    for name in session.into_iter().chain(["PERL5LIB", "UNSET"]) {
        assert!(!env.iter().any(|var| var.starts_with(&format!("{name}="))));
    }
}

#[test]
fn no_library_of_the_jail_is_loaded_into_what_the_broker_runs_for_a_job() {
    // The last one could be a path that only the jail of another repository can write to.
    for dirs in ["@base@/extra/lib:/none", "/none:", "/none"] {
        let b = Broker::spawn(&bash(), |base, command| {
            command
                .current_dir(base.join("root"))
                .env(
                    "LD_LIBRARY_PATH",
                    dirs.replace("@base@", base.to_str().unwrap()),
                )
                .env("CLAUDE_JAIL_PASS_LD_LIBRARY_PATH", "/none");
        });

        assert_eq!(b.start_job("train"), run(0, "started train\n", ""));
        assert_eq!(b.job(&["list"]).0, 0);
        assert_eq!(b.job(&["stop", "train"]), run(0, "stopping\n", ""));

        for file in ["launcher.env", "systemctl-show.env", "systemctl-stop.env"] {
            let env = fs::read_to_string(b.file(file)).unwrap();
            let env: Vec<&str> = env.split('\0').collect();

            assert!(env.contains(&"PWD=/"), "{file}: {env:?}");
            assert!(
                !env.iter()
                    .any(|var| var.starts_with("LD_") || var.starts_with("CLAUDE_JAIL_PASS_")),
                "{file}: {env:?}"
            );
        }
    }
}

#[test]
fn the_prompt_shows_what_the_job_gets_and_quotes_the_request() {
    for (gpu, shown, git) in [("1", "yes", true), ("0", "no", false), ("", "no", true)] {
        let b = Broker::spawn(&bash(), |base, command| {
            command.env("HOME", base).env("CLAUDE_GPU", gpu);
        });

        fs::create_dir(b.root.join("src")).unwrap();
        b.zenity.set("answer", "1");

        if git {
            fs::write(b.root.join(".git"), "gitdir: /elsewhere\n").unwrap();
        }

        let (warning, except) = if git {
            ("", ", except the repository's .git")
        } else {
            (
                " The directory has no .git, and the job can create one, which git on the host \
                 would follow.",
                "",
            )
        };

        for (cwd, dir) in [(b.root(), "."), (b.path("src"), "src")] {
            let raw = job_line(start("train", "python train.py", &cwd, REASON));

            assert_eq!(
                b.exchange(&raw),
                reply(125, "", "jail-job: denied or not answered in time\n")
            );

            let prompt = b.zenity.prompts().pop().unwrap();
            let [who, command, place, reason, rights] = blocks(&prompt);

            assert_eq!(
                who.replace('\n', " "),
                format!(
                    "Claude jail {UNIT} asks to start a job that outlives the session.{warning}"
                )
            );
            assert_eq!(command, "» python train.py");
            assert_eq!(
                place,
                format!(
                    "Job:\n» train\nRepository:\n{}\nDirectory in the repository:\n» {dir}\n\
                     GPU: {shown}",
                    quoted(&b.root())
                )
            );
            assert_eq!(
                reason,
                format!("Unchecked reason from the session:\n» {REASON}")
            );
            assert_eq!(
                rights.replace('\n', " "),
                format!(
                    "The job has the network and docker, and can write to these paths{except}: \
                     ~/root, ~/.cache/claude-jail, ~/data."
                )
            );
        }

        assert!(!b.launched() && b.records().is_empty());
    }
}

#[test]
fn the_prompt_marks_every_row_of_writable_directories_that_could_forge_rows() {
    for name in forging_roots() {
        let b = Broker::spawn(&bash(), |base, command| {
            fs::create_dir_all(base.join(&name)).unwrap();
            symlink(base.join(&name), base.join("data")).unwrap();
            command.env("HOME", base);
        });

        assert_eq!(b.start_job("train"), run(0, "started train\n", ""));

        let prompt = &b.zenity.prompts()[0];
        let [_, command, _, reason, rights] = blocks(prompt);

        assert_eq!(command, "» python train.py");
        assert_eq!(
            reason,
            format!("Unchecked reason from the session:\n» {REASON}")
        );
        assert_eq!(
            quoted_list(rights),
            (
                "The job has the network and docker, and can write to these paths:".into(),
                format!(
                    "~/root, ~/.cache/claude-jail, ~/data, {}",
                    shown_root(&name)
                )
            )
        );
    }
}

#[test]
fn the_longest_values_can_be_approved_and_cannot_forge_a_row() {
    let b = Broker::start();
    let [name, cmd, cwd, reason] = longest(&b);

    let started = finished(
        b.jail_job(&["start", "--name", &name, "--reason", &reason, &cmd])
            .current_dir(&cwd)
            .output()
            .unwrap(),
    );

    assert_eq!(cmd.len(), 1000);
    assert_eq!(started, run(0, &format!("started {name}\n"), ""));

    let prompt = &b.zenity.prompts()[0];

    assert_eq!(
        prompt.lines().filter(|row| row.starts_with("GPU:")).count(),
        1
    );
    assert!(
        prompt.lines().all(|row| row.chars().count() <= 73),
        "{prompt}"
    );
    assert_eq!(b.records()[0].cmd, cmd);
}

#[test]
fn a_bad_start_is_refused_without_a_prompt() {
    let b = Broker::start();
    let root = b.root();

    symlink("/", b.path("up")).unwrap();

    let cases = [
        (
            start("", "true", &root, REASON),
            "the name must be 1 to 32 ",
        ),
        (
            start("../x", "true", &root, REASON),
            "the name must be 1 to 32 ",
        ),
        (
            start("a b", "true", &root, REASON),
            "the name must be 1 to 32 ",
        ),
        (
            start("a\n", "true", &root, REASON),
            "the name must be 1 to 32 ",
        ),
        (
            start(&"a".repeat(33), "true", &root, REASON),
            "the name must be 1 to 32 ",
        ),
        (start("a", "", &root, REASON), "cmd must be 1 to 1000 "),
        (
            start("a", &"x".repeat(1001), &root, REASON),
            "cmd must be 1 to 1000 ",
        ),
        (
            start("a", "a\nb", &root, REASON),
            "cmd and cwd must be printable ",
        ),
        (
            start("a", "true", &root, "short"),
            "the reason must be 10 to 120 ",
        ),
        (
            start("a", "true", "/", REASON),
            "cwd not shared with host; ",
        ),
        (
            start("a", "true", "/missing", REASON),
            "cwd not shared with host; ",
        ),
        (
            start("a", "true", &b.path("up"), REASON),
            "cwd not shared with host; ",
        ),
        (
            json!({ "job": "logs", "name": "../x", "lines": 1 }),
            "the name must be 1 to 32 ",
        ),
        (
            json!({ "job": "stop", "name": "*" }),
            "the name must be 1 to 32 ",
        ),
    ];

    for (request, message) in cases {
        let (code, out, err) = b.exchange(&job_line(request.clone()));

        assert!(
            code == Some(125) && out.is_empty() && err.starts_with(&format!("jail-job: {message}")),
            "{request}: {err}"
        );
    }

    assert!(b.zenity.prompts().is_empty());
    assert!(!b.launched() && b.records().is_empty());
}

#[test]
fn a_malformed_job_request_is_refused_without_a_prompt() {
    let b = Broker::start();
    let root = b.root();
    let long = format!(": {}", "x".repeat(5000));
    let (code, _, err) = b.job(&["start", "--name", "a", "--reason", REASON, &long]);

    assert!(
        code == 125 && err.starts_with("jail-job: cmd must be 1 to 1000 "),
        "{err}"
    );

    let mut extra = start("a", "true", &root, REASON);

    extra["gpu"] = json!(true);

    for request in [
        extra,
        json!({ "job": "list", "root": "/" }),
        json!({ "job": "list", "cmd": "true", "cwd": root, "reason": REASON }),
        json!({ "job": "logs", "name": "a", "lines": -1 }),
        json!({ "job": "logs", "name": "a", "lines": 1, "id": "1-1" }),
        json!({ "job": "stop", "name": ["a"] }),
        json!({ "job": "prune" }),
        json!({ "job": null }),
    ] {
        assert_eq!(
            b.exchange(&job_line(request)),
            reply(125, "", "jail-job: malformed request\n")
        );
    }

    assert!(b.zenity.prompts().is_empty());
    assert!(!b.launched() && b.records().is_empty());
}

#[test]
fn a_name_is_free_again_once_its_job_has_ended() {
    let b = Broker::start();
    let taken = "jail-job: a job named train still runs in this repository; take another name or \
                 stop it\n";
    let other = b.add("train", "/elsewhere", RUNNING, b"", DAY);

    assert_eq!(b.start_job("train"), run(0, "started train\n", ""));

    let first = b.records()[0].id.clone();

    assert_eq!(b.start_job("train"), run(125, "", taken));
    b.set_state(&first, "deactivating stop-sigterm 0 0");
    assert_eq!(b.start_job("train"), run(125, "", taken));
    assert_eq!(b.zenity.prompts().len(), 1);
    b.set_state(&first, "failed failed 1 143");
    assert_eq!(b.start_job("train"), run(0, "started train\n", ""));
    assert_eq!(b.records().len(), 3);
    assert!(b.records().iter().any(|record| record.id == other));
}

#[test]
fn a_name_taken_while_the_prompt_is_open_is_refused_after_the_approval() {
    let b = Broker::start();

    b.zenity.hold_prompt();

    let refused = thread::scope(|s| {
        let refused = s.spawn(|| b.start_job("train"));

        assert!(b.zenity.entered());
        b.add("train", &b.root(), RUNNING, b"", Duration::ZERO);
        b.zenity.set("release", "");
        refused.join().unwrap()
    });

    assert_eq!(refused.0, 125);
    assert!(
        refused
            .2
            .starts_with("jail-job: a job named train still runs"),
        "{refused:?}"
    );
    assert!(!b.launched());
    assert_eq!(b.records().len(), 1);
}

#[test]
fn the_record_says_whether_the_prompt_was_shown_with_a_git() {
    for git in [true, false] {
        let b = Broker::start();
        let path = b.root.join(".git");

        if git {
            fs::create_dir(&path).unwrap();
        }

        b.zenity.hold_prompt();
        thread::scope(|s| {
            let started = s.spawn(|| b.start_job("train"));

            assert!(b.zenity.entered());

            if git {
                fs::remove_dir(&path).unwrap();
            } else {
                fs::create_dir(&path).unwrap();
            }

            b.zenity.set("release", "");
            assert_eq!(started.join().unwrap(), run(0, "started train\n", ""));
        });
        assert_eq!(b.records()[0].git, git);
    }
}

#[test]
fn an_approved_start_checks_the_name_and_waits_only_for_a_while_under_the_lock() {
    for released in [true, false] {
        let b = Broker::start();
        let root = b.home().join(job::ROOT);

        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&root, Permissions::from_mode(0o700)).unwrap();

        let mut lock =
            Some(Flock::lock(File::open(&root).unwrap(), FlockArg::LockExclusive).unwrap());
        let refused = thread::scope(|s| {
            let refused = s.spawn(|| b.start_job("train"));

            assert!(wait_until(|| !b.log.lines().is_empty(), WAIT));
            assert!(b.log.lines()[0].starts_with(&format!("{UNIT} allowed job=train ")));

            if released {
                b.add("train", &b.root(), RUNNING, b"", Duration::ZERO);
                lock = None;
            }

            refused.join().unwrap()
        });
        let message = if released {
            "a job named train still runs in this repository; take another name or stop it"
        } else {
            "a job is just being started; try again"
        };

        assert_eq!(refused, run(125, "", &format!("jail-job: {message}\n")));
        assert!(!b.launched());
        assert_eq!(b.records().len(), usize::from(released));
        drop(lock);
    }
}

#[test]
fn a_failed_launch_leaves_no_job_and_returns_the_last_line() {
    let b = Broker::start();

    for (launch, message) in [
        (
            "echo note; echo 'no \u{1b}[2Jroute' >&2; exit 1",
            "no ??????[2Jroute",
        ),
        ("echo 'Fatal: refused.'; exit 2", "Fatal: refused."),
        ("exit 1", "the launcher failed with exit status: 1"),
    ] {
        let message = message.replace("??????", "?");

        fs::write(b.file("launch"), launch).unwrap();
        assert_eq!(
            b.start_job("train"),
            run(
                125,
                "",
                &format!("jail-job: the job did not start: {message}\n")
            )
        );
        assert!(b.log.last_log(&format!(
            "{UNIT} job-failed job=train error=\"the job did not start: {message}\""
        )));
    }

    assert_eq!(fs::read_dir(b.home().join(job::ROOT)).unwrap().count(), 0);
    assert_eq!(
        b.systemctl_calls()
            .matches("--user reset-failed claude-job-")
            .count(),
        3
    );
}

#[test]
fn a_failed_launch_keeps_a_job_that_may_still_run() {
    for (launch, fate) in [
        (
            "echo 'active running 0 0' > \"${0%/*}/claude-job-$id.service\"; echo late >&2; exit 1",
            "was told to stop",
        ),
        (
            "touch \"${0%/*}/fail\"; echo late >&2; exit 1",
            "could not be stopped and may still run",
        ),
    ] {
        let b = Broker::start();

        fs::write(b.file("launch"), launch).unwrap();
        assert_eq!(
            b.start_job("train"),
            run(
                125,
                "",
                &format!("jail-job: the job did not start: late; it {fate}, see jail-job list\n")
            )
        );
        assert_eq!(b.records().len(), 1);
        assert!(!b.systemctl_calls().contains("reset-failed"));
    }
}

#[test]
fn a_client_that_leaves_stops_the_prompt_but_not_the_launch() {
    let b = Broker::start();
    let raw = job_line(start("train", "true", &b.root(), REASON));

    b.zenity.hold_prompt();

    let conn = b.connect(&raw);

    assert!(b.zenity.entered());
    drop(conn);
    b.zenity.set("release", "");
    assert!(wait_until(
        || b.log
            .lines()
            .iter()
            .any(|l| l.starts_with(&format!("{UNIT} gone job=train "))),
        WAIT
    ));
    assert!(!b.launched() && b.records().is_empty());

    fs::write(
        b.file("launch"),
        "touch \"${0%/*}/launching\"; while [[ ! -e ${0%/*}/go ]]; do sleep 0.05; done",
    )
    .unwrap();

    let conn = b.connect(&raw);

    assert!(wait_until(|| b.file("launching").exists(), WAIT));
    drop(conn);
    fs::write(b.file("go"), "").unwrap();
    assert!(wait_until(
        || b.log
            .lines()
            .iter()
            .any(|l| l.starts_with(&format!("{UNIT} job-start job=train "))),
        WAIT
    ));
    assert_eq!(b.records().len(), 1);
}

#[test]
fn a_client_that_leaves_while_another_broker_launches_starts_nothing() {
    let b = Broker::start();
    let root = b.home().join(job::ROOT);

    fs::create_dir_all(&root).unwrap();
    fs::set_permissions(&root, Permissions::from_mode(0o700)).unwrap();

    let lock = Flock::lock(File::open(&root).unwrap(), FlockArg::LockExclusive).unwrap();
    let conn = b.connect(&job_line(start("train", "true", &b.root(), REASON)));

    assert!(wait_until(|| !b.log.lines().is_empty(), WAIT));
    drop(conn);

    let states = || {
        b.job(&["list"])
            .1
            .lines()
            .map(|row| row.split_whitespace().take(2).collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>()
    };

    // Too old for the launch that holds the lock.
    b.add("old", &b.root(), "inactive dead 0 0", b"", DAY);
    assert_eq!(states(), ["old unknown"]);
    assert_eq!(
        b.job(&["stop", "old"]),
        run(0, "old no longer runs: unknown\n", "")
    );
    // Neither waits for the other broker.
    b.add("other", &b.root(), RUNNING, b"", Duration::ZERO);
    assert_eq!(b.job(&["list"]).0, 0);
    assert_eq!(b.job(&["stop", "other"]), run(0, "stopping\n", ""));
    b.set_state(&b.records()[0].id, "inactive dead 0 0");
    assert_eq!(states(), ["other starting", "old unknown"]);
    assert_eq!(
        b.job(&["stop", "other"]),
        run(
            125,
            "",
            "jail-job: a job is just being started; try again\n"
        )
    );
    drop(lock);
    assert!(b.log.last_log(&format!(
        "{UNIT} job-failed job=train error=\"client left before the launch\""
    )));
    assert_eq!(states(), ["other unknown", "old unknown"]);
    assert!(!b.launched());
    assert_eq!(b.records().len(), 2);
}

#[test]
fn the_record_names_the_root_the_broker_started_with() {
    let b = Broker::start();
    let old = fs::metadata(&b.root).unwrap();

    fs::rename(&b.root, b.file("moved")).unwrap();
    fs::create_dir(&b.root).unwrap();

    assert_eq!(b.start_job("train"), run(0, "started train\n", ""));
    assert_eq!(b.records()[0].ino, old.ino());
    assert_ne!(old.ino(), fs::metadata(&b.root).unwrap().ino());
}

#[test]
fn a_directory_others_can_open_holds_no_jobs() {
    let b = Broker::start();
    let root = b.home().join(job::ROOT);

    fs::create_dir_all(&root).unwrap();
    fs::set_permissions(&root, Permissions::from_mode(0o755)).unwrap();

    assert_eq!(
        b.start_job("train"),
        run(
            125,
            "",
            "jail-job: the jobs cannot be read: ~/.local/state/claude-job is not a private \
             directory of the user\n"
        )
    );
    assert!(!b.launched());
}

#[test]
fn jobs_started_within_one_second_get_ids_of_their_own() {
    let b = Broker::start();

    for name in ["a", "b", "c"] {
        assert_eq!(b.start_job(name).0, 0);
    }

    assert_eq!(b.records().len(), 3);
}
