use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use host_service::job::{self, Record};

use crate::fixture::{
    Fixture, IDLE_SCAN, Run, SCAN_DONE, SETTINGS, WORKER, cargo_profile_dir, real, set_mode,
};

const JOBS: &str = env!("CARGO_BIN_EXE_agent-sweep-jobs");
const ID: &str = "1766620800-42";
const SESSION: &str = "claude-jail-42.service";
const RUNS: &str = "populated 1\nfrozen 0\n";
const ENDED: &str = "populated 0\nfrozen 0\n";

fn slice(f: &Fixture) -> PathBuf {
    f.base.join("cgroup/claude.slice")
}

fn unit(f: &Fixture, id: &str, events: &str) -> PathBuf {
    named_unit(f, &job::unit(id), events)
}

fn named_unit(f: &Fixture, name: &str, events: &str) -> PathBuf {
    let dir = slice(f).join(name);
    let file = dir.join("cgroup.events");

    fs::create_dir_all(&dir).unwrap();
    fs::write(&file, events).unwrap();

    file
}

fn record(f: &Fixture, root: &str) -> PathBuf {
    let dir = job::dir(&f.base.join("home"), ID);
    let file = dir.join(job::RECORD);
    let record = Record {
        id: ID.to_owned(),
        name: "train".to_owned(),
        root: root.to_owned(),
        dev: 1,
        ino: 1,
        git: true,
        cwd: root.to_owned(),
        cmd: "true".to_owned(),
        reason: "a test".to_owned(),
        gpu: false,
        started: 1,
    };

    fs::create_dir_all(&dir).unwrap();
    fs::write(&file, serde_json::to_vec(&record).unwrap()).unwrap();
    fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();

    file
}

fn session(f: &Fixture, root: &[u8]) -> PathBuf {
    let dir = f.base.join("run").join(job::SESSIONS);
    let file = dir.join(SESSION);

    fs::create_dir_all(&dir).unwrap();
    fs::write(&file, root).unwrap();
    fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();

    file
}

fn scan(f: &Fixture) -> Run {
    f.run(
        f.command(JOBS)
            .arg(f.base.join("cgroup"))
            .arg(f.base.join("home"))
            .arg(f.base.join("run").join(job::SESSIONS)),
        b"",
    )
}

fn assert_jobs(f: &Fixture, jobs: &str, case: &str) {
    let run = scan(f);

    assert!(run.status.success(), "{case}: {}", run.stderr);
    assert_eq!(run.stdout, jobs, "{case}");
}

fn assert_refused(f: &Fixture, message: &str, case: &str) {
    let run = scan(f);

    assert_eq!(run.status.code(), Some(1), "{case}");
    assert!(run.stderr.contains(message), "{case}: {}", run.stderr);
}

#[test]
fn job_counts_as_running_unless_its_cgroup_is_empty() {
    let f = Fixture::without_namespaces();

    record(&f, "/repo");

    for events in [RUNS, "frozen 0\n", "populated\n", ""] {
        unit(&f, ID, events);
        assert_jobs(&f, "job:/repo\0", events);
    }

    let events = unit(&f, ID, ENDED);

    assert_jobs(&f, "", ENDED);
    set_mode(&[events], 0o000);
    assert_jobs(&f, "job:/repo\0", "unreadable cgroup.events");
}

#[test]
fn ended_job_needs_no_valid_record() {
    let f = Fixture::without_namespaces();
    let events = unit(&f, ID, ENDED);

    unit(&f, "x", ENDED);
    assert_jobs(&f, "", "no record");
    fs::write(record(&f, "/repo"), "{").unwrap();
    assert_jobs(&f, "", "malformed record");
    fs::remove_file(&events).unwrap();
    assert_jobs(&f, "", "no cgroup.events");
    fs::remove_dir(events.parent().unwrap()).unwrap();
    assert_jobs(&f, "", "no cgroup");
}

#[test]
fn running_job_without_a_valid_record_is_an_error() {
    let f = Fixture::without_namespaces();
    let message = format!("cannot tell which repository the running claude-job-{ID}.service uses");

    for events in [RUNS, "populated\n", ""] {
        unit(&f, ID, events);
        assert_refused(&f, &message, "no record");
        set_mode(&[record(&f, "/repo")], 0o644);
        assert_refused(&f, &message, "record of others");

        let file = record(&f, "/repo");

        set_mode(std::slice::from_ref(&file), 0o000);
        assert_refused(&f, &message, "unreadable record");
        fs::remove_file(file).unwrap();
        record(&f, "repo");
        assert_refused(&f, &message, "relative repository");
        fs::write(record(&f, "/repo"), "{").unwrap();
        assert_refused(&f, &message, "malformed record");

        record(&f, "/repo");
        unit(&f, "x", events);
        assert_refused(&f, "running claude-job-x.service", "invalid id");
        unit(&f, "x", ENDED);
        fs::remove_file(record(&f, "/repo")).unwrap();
    }
}

#[test]
fn session_counts_as_running_unless_its_cgroup_is_empty() {
    let f = Fixture::without_namespaces();

    session(&f, b"/a repo\n");

    for events in [RUNS, "populated\n", ""] {
        named_unit(&f, SESSION, events);
        assert_jobs(&f, "job:/a repo\n\0", events);
    }

    let events = named_unit(&f, SESSION, ENDED);

    assert_jobs(&f, "", ENDED);
    fs::remove_dir_all(events.parent().unwrap()).unwrap();
    assert_jobs(&f, "", "no cgroup");
}

#[test]
fn running_session_without_a_valid_record_is_an_error() {
    let f = Fixture::without_namespaces();
    let message = format!("cannot tell which repository the running {SESSION} uses");
    let longest = format!("/{}", "a".repeat(4095));

    named_unit(&f, SESSION, RUNS);
    assert_refused(&f, &message, "no record");

    for root in ["", "repo", &format!("{longest}a")] {
        session(&f, root.as_bytes());
        assert_refused(&f, &message, root);
    }

    let file = session(&f, longest.as_bytes());

    assert_jobs(&f, &format!("job:{longest}\0"), "longest path");
    set_mode(std::slice::from_ref(&file), 0o644);
    assert_refused(&f, &message, "record of others");
    fs::rename(&file, f.base.join("moved")).unwrap();
    symlink(f.base.join("moved"), &file).unwrap();
    assert_refused(&f, &message, "symlink");

    named_unit(&f, SESSION, ENDED);
    assert_jobs(&f, "", "ended session");
}

#[test]
fn other_running_unit_in_the_slice_is_an_error() {
    let f = Fixture::without_namespaces();
    let name = "other.service";

    named_unit(&f, name, ENDED);
    fs::write(slice(&f).join("cgroup.procs"), "").unwrap();
    assert_jobs(&f, "", "ended unit and a file");
    named_unit(&f, name, RUNS);
    assert_refused(
        &f,
        "the running other.service uses: neither a job nor a session",
        "running unit",
    );
}

#[test]
fn unreadable_cgroup_tree_is_an_error() {
    let f = Fixture::without_namespaces();
    let cgroup = f.base.join("cgroup");

    assert_refused(&f, "cannot read", "no manager");
    fs::create_dir(&cgroup).unwrap();
    assert_jobs(&f, "", "no slice");
    fs::create_dir(slice(&f)).unwrap();
    assert_jobs(&f, "", "no jobs");

    for dir in [slice(&f), cgroup] {
        set_mode(std::slice::from_ref(&dir), 0o000);
        assert_refused(&f, "cannot read", "unreadable directory");
        set_mode(&[dir], 0o755);
    }
}

fn sweep_beside_job(f: &Fixture, root: &str) {
    f.sweep_with(&["/nonexistent", &format!("job:{root}"), SCAN_DONE]);
}

fn idle_worktree(f: &Fixture, wt: &Path) -> PathBuf {
    let profile = wt.join("target/debug");

    f.worktree(wt);
    cargo_profile_dir(&profile);
    f.backdate(wt);

    profile
}

#[test]
fn job_in_a_main_checkout_keeps_it_and_what_is_nested_in_it() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let sibling = f.root.join("sibling");
    let swept = f.repo.join("target/swept");

    sweep_beside_job(&f, &format!("{}/clone", real(&f.repo)));
    assert!(!swept.exists(), "a checkout around a job's root was swept");

    let nested = idle_worktree(&f, &f.repo.join(".claude/worktrees/nested"));

    idle_worktree(&f, &sibling);
    sweep_beside_job(&f, &real(&f.repo));
    assert!(!swept.exists(), "the job's main checkout was swept");
    assert!(nested.exists(), "a worktree in the job's root was stripped");
    assert!(!sibling.exists(), "a worktree outside the root was kept");
}

#[test]
fn job_in_a_linked_worktree_keeps_only_that_worktree() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let wt = f.repo.join(".claude/worktrees/nested");
    let profile = idle_worktree(&f, &wt);

    sweep_beside_job(&f, &real(&wt));
    assert!(profile.exists(), "the job's worktree was stripped");
    assert!(
        f.repo.join("target/swept").exists(),
        "a job in a nested worktree kept the main checkout from being swept"
    );

    sweep_beside_job(&f, &format!("{} (deleted)", real(&wt)));
    assert!(!wt.exists(), "the job's path was changed");
}

#[test]
fn planted_filter_cannot_read_records() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let home = f.base.join("home");
    let seen = f.base.join("seen");
    let record = record(&f, "/repo");
    let session = session(&f, b"/repo\n");

    idle_worktree(&f, &f.root.join("wt"));
    f.git(
        &f.repo,
        &[
            "config",
            "filter.x.clean",
            &format!(
                "{{ echo ran; cat '{}' '{}'; }} >> '{}' 2>/dev/null; cat",
                record.display(),
                session.display(),
                seen.display()
            ),
        ],
    );
    fs::write(f.repo.join(".git/info/attributes"), "* filter=x\n").unwrap();

    for root in [&f.root, &home] {
        let run = f.sweep(&["--dry-run", root.to_str().unwrap()], &IDLE_SCAN);
        let text = fs::read_to_string(&seen).expect("the clean filter never ran");

        assert!(run.status.success(), "sweep failed: {}", run.stderr);
        assert!(text.lines().all(|line| line == "ran"), "{text}");
        fs::remove_file(&seen).unwrap();
    }
}

#[test]
fn base_directory_that_is_not_absolute_stops_the_sweep() {
    let f = Fixture::without_namespaces();

    for name in ["HOME", "XDG_RUNTIME_DIR"] {
        for dir in [None, Some(""), Some("home")] {
            let mut command = f.command(WORKER);

            command.envs(SETTINGS).arg(&f.root).env_remove(name);
            command.envs(dir.map(|dir| (name, dir)));

            let run = f.run(&mut command, b"/nonexistent\0agent-sweep: scan complete\0");

            assert_eq!(run.status.code(), Some(1), "{name} {dir:?}");
            assert!(run.stderr.contains(name), "{dir:?}: {}", run.stderr);
        }
    }
}
