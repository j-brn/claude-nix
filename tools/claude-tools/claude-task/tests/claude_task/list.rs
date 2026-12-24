use std::fs;
use std::fs::File;
use std::os::unix::fs::symlink;
use std::process::Output;
use std::time::{Duration, SystemTime};

use nix::fcntl::{Flock, FlockArg};
use nix::sys::stat::Mode;
use nix::unistd::mkfifo;

use crate::fixture::{
    DONE, GENERATED, Home, TASK, changed, on_terminal, root_entries, text, tmux_calls,
};

fn list_call(sock: &str) -> Vec<String> {
    ["-N", "-S", sock, "list-sessions", "-F", "#{session_name}"]
        .map(String::from)
        .into()
}

#[test]
fn list_prints_nothing_and_creates_nothing_without_a_task() {
    let fx = Home::new();
    let empty = |output: Output| {
        assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
        assert_eq!((text(&output.stdout), text(&output.stderr)), ("", ""));
    };

    empty(fx.list_tasks(&[]));
    assert!(!fx.home.join(".local").exists());

    fs::create_dir_all(fx.root()).unwrap();
    empty(fx.list_tasks(&[]));
    assert!(root_entries(&fx.root()).is_empty());

    assert!(!fx.run.join("claude-task").exists());
    assert!(tmux_calls(&fx.short).is_empty());
    assert!(!fx.file("cat-argv").exists() && !fx.claude_ran());
}

#[test]
fn list_shows_a_task_whose_launcher_runs_without_children() {
    let fx = Home::new();

    fx.task(TASK);

    let _launcher = fx.launcher(TASK);
    let output = fx.list_tasks(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "demo - meta\n");
    assert!(tmux_calls(&fx.short).is_empty());
}

#[test]
fn list_shows_the_children_of_a_task_without_a_launcher() {
    let fx = Home::new();

    fx.task(TASK);

    // Prompt sessions on the task server get tmux's numbered names and have no launch record.
    let sock = fx.sessions(
        TASK,
        &["0", "app", "lib_rs", "a.b", "\x1b[31mred", "spare"],
        &["app", "lib_rs", "a.b", "\x1b[31mred"],
    );
    let output = fx.list_tasks(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "demo - - app lib_rs\n");
    assert_eq!(tmux_calls(&fx.short), [list_call(&sock)]);
    assert!(!fx.root().join("demo.state/lock").exists());
}

#[test]
fn list_shows_a_named_task_by_name_and_id_in_id_order() {
    let fx = Home::new();
    let root = fx.root();

    fx.task(GENERATED);
    fx.task(TASK);
    symlink(GENERATED, root.join("alpha")).unwrap();
    symlink(TASK, root.join("beta")).unwrap();
    symlink("task-1211-1031", root.join("ghost")).unwrap();

    let _launcher = fx.launcher(GENERATED);
    let calls = [
        fx.sessions(TASK, &["app"], &["app"]),
        fx.sessions(GENERATED, &["lib_rs"], &["lib_rs"]),
    ];

    // Followed as a task, the name would show the children of this runtime directory.
    fx.sessions("alpha", &["spare"], &["spare"]);

    let output = fx.list_tasks(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!("demo - - app\n{GENERATED} alpha meta lib_rs\n")
    );
    assert_eq!(tmux_calls(&fx.short), calls.map(|sock| list_call(&sock)));
}

#[test]
fn list_shows_stale_tasks_as_inactive_and_skips_entries_that_are_no_task() {
    let fx = Home::new();
    let root = fx.root();

    fx.task(TASK);
    fx.task("idle");
    File::create(root.join("idle.state/lock")).unwrap();
    fs::create_dir_all(root.join("Bad")).unwrap();
    fs::write(root.join("stray"), "").unwrap();
    fs::write(root.join("demo.sock"), "").unwrap();

    // A stale socket whose server is gone lists nothing; one left with only a prompt session.
    let stale = fx.sessions(TASK, &[], &["app"]);
    let prompt = fx.sessions("idle", &["0"], &[]);

    for id in ["Bad", "stray", "ghost"] {
        fx.sessions(id, &["app"], &["app"]);
    }

    let output = fx.list_tasks(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        (text(&output.stdout), text(&output.stderr)),
        ("demo - inactive -\nidle - inactive -\n", "")
    );
    assert_eq!(
        tmux_calls(&fx.short),
        [list_call(&stale), list_call(&prompt)]
    );
}

#[test]
fn list_with_a_task_a_repository_or_a_handoff_is_refused() {
    let fx = Home::new();
    let app = fx.repo("projects/app");
    let handoff = fx.handoffs().join("plan.md").display().to_string();

    fs::write(&handoff, "# plan\n").unwrap();

    for args in [
        vec![TASK],
        vec!["list"],
        vec![app.as_str()],
        vec![TASK, app.as_str()],
        vec!["--from", &handoff],
    ] {
        let output = fx.list_tasks(&args);
        let stderr = text(&output.stderr);

        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert_eq!(text(&output.stdout), "", "{args:?}");
        assert!(
            stderr.contains("'--list' cannot be used with"),
            "{args:?}: {stderr}"
        );
    }
    assert!(!fx.home.join(".local").exists());
    assert!(tmux_calls(&fx.short).is_empty());
}

#[test]
fn list_leaves_the_launchers_lock_free_and_creates_none() {
    let fx = Home::new();
    let lock = fx.root().join(format!("{GENERATED}.state/lock"));

    fx.task(TASK);
    fx.task(GENERATED);
    File::create(&lock).unwrap();
    fx.sessions(TASK, &["app"], &["app"]);
    fx.sessions(GENERATED, &["app"], &["app"]);

    let output = fx.list_tasks(&[]);

    assert_eq!(
        text(&output.stdout),
        format!("demo - - app\n{GENERATED} - - app\n")
    );
    assert!(!fx.root().join("demo.state/lock").exists());
    assert!(Flock::lock(File::open(&lock).unwrap(), FlockArg::LockExclusiveNonblock).is_ok());
}

#[test]
fn list_on_a_terminal_prints_without_a_private_tmux() {
    let fx = Home::new();

    fx.task(TASK);

    let sock = fx.sessions(TASK, &["app"], &["app"]);
    let (code, shown, _) = on_terminal(fx.start_command(&["--list"]), "");

    assert_eq!((code, shown.as_str()), (Some(0), "demo - - app\n"));
    assert_eq!(tmux_calls(&fx.short), [list_call(&sock)]);
    assert!(!fx.run.join("claude-tmux").exists());
}

const CHANGED: &str = "2025-12-11T10:30";

#[test]
fn list_shows_an_inactive_task_with_its_sessions_counts_and_last_change() {
    let fx = Home::new();
    let earlier = changed() - Duration::from_secs(3600);

    fx.task(TASK);
    fx.task(GENERATED);
    symlink(GENERATED, fx.root().join("alpha")).unwrap();
    fx.out_status(
        TASK,
        "lib_rs",
        "# status\na | done | -\nb | parked | -\nc | working | x\n",
        earlier,
    );
    fx.out_status(TASK, "app+api", DONE, changed());
    fx.out_status(TASK, "app", "one | done | -\ntwo | waiting | -\n", earlier);

    let output = fx.list_tasks(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!(
            "demo - inactive app=1/2 app+api=1/1 lib_rs=1/3 {CHANGED}\n\
             {GENERATED} alpha inactive -\n"
        )
    );
    assert!(tmux_calls(&fx.short).is_empty());
}

#[test]
fn list_marks_a_task_done_only_with_every_package_done_and_a_report() {
    let fx = Home::new();
    let root = fx.root();
    let ids = [
        "cleared",
        "done",
        "no-package",
        "no-report",
        "parked",
        "report-dir",
        "report-link",
        "status-link",
        "unlaunched",
    ];

    for id in ids {
        fx.task(id);

        if id != "no-report" {
            fs::write(root.join(id).join("report.md"), "# report\n").unwrap();
        }
    }
    for id in ["done", "no-report", "report-dir", "report-link"] {
        fx.out_status(id, "app", "a | done | -\nb | done | -\n", changed());
    }
    fx.out_status(
        "no-package",
        "app",
        "# status\na | finished | -\n",
        changed(),
    );
    fx.out_status("parked", "app", "a | done | -\nb | parked | -\n", changed());

    for id in ["report-dir", "report-link"] {
        fs::remove_file(root.join(id).join("report.md")).unwrap();
    }
    fs::create_dir(root.join("report-dir/report.md")).unwrap();
    symlink(
        root.join("done/report.md"),
        root.join("report-link/report.md"),
    )
    .unwrap();
    fs::create_dir_all(root.join("status-link.out/app")).unwrap();
    symlink(
        root.join("done.out/app/status.md"),
        root.join("status-link.out/app/status.md"),
    )
    .unwrap();
    fs::create_dir_all(root.join("unlaunched.out/app")).unwrap();
    fs::write(root.join("cleared.state/clearing"), "").unwrap();

    let output = fx.list_tasks(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!(
            "cleared - done -\n\
             done - done app=2/2 {CHANGED}\n\
             no-package - inactive app=0/0 {CHANGED}\n\
             no-report - inactive app=2/2 {CHANGED}\n\
             parked - inactive app=1/2 {CHANGED}\n\
             report-dir - inactive app=2/2 {CHANGED}\n\
             report-link - inactive app=2/2 {CHANGED}\n\
             status-link - inactive app=- -\n\
             unlaunched - inactive app=- -\n"
        )
    );
}

#[test]
fn list_prints_nothing_of_its_own_from_a_hostile_out_directory() {
    let fx = Home::new();
    let root = fx.root();
    let out = root.join("demo.out");
    let elsewhere = fx.file("elsewhere");

    fx.task(TASK);
    fx.task("other");
    fs::write(root.join("demo/report.md"), "# report\n").unwrap();
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("status.md"), DONE).unwrap();
    fx.out_status(
        TASK,
        "pkg",
        "\x1b[2J | done | -\nok | done | \x1b[2J\n",
        changed(),
    );

    for name in ["a.b", "\x1b[31mred"] {
        fx.out_status(TASK, name, DONE, changed());
    }
    for name in ["app", "fifo"] {
        fs::create_dir(out.join(name)).unwrap();
    }
    symlink(&elsewhere, out.join("link")).unwrap();
    fs::write(out.join("file"), DONE).unwrap();
    symlink(elsewhere.join("status.md"), out.join("app/status.md")).unwrap();
    mkfifo(&out.join("fifo/status.md"), Mode::S_IRWXU).unwrap();
    symlink(&out, root.join("other.out")).unwrap();

    let output = fx.list_tasks(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!("demo - inactive app=- fifo=- pkg=1/1 {CHANGED}\nother - inactive -\n")
    );
}

#[test]
fn list_shows_a_member_never_launched_without_progress_and_still_done() {
    let fx = Home::new();
    let root = fx.root();

    fx.task(TASK);
    fx.out_status(TASK, "app", DONE, changed());
    fs::create_dir(root.join("demo.out/lib_rs")).unwrap();
    fs::write(root.join("demo/report.md"), "# report\n").unwrap();

    let output = fx.list_tasks(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!("demo - done app=1/1 lib_rs=- {CHANGED}\n")
    );
}

#[test]
fn list_dates_a_change_in_the_future_now_and_survives_one_before_1970() {
    let fx = Home::new();
    let epoch = SystemTime::UNIX_EPOCH;

    fx.task("future");
    fx.task("past");
    fx.out_status(
        "future",
        "app",
        DONE,
        epoch + Duration::from_secs(4_102_444_800),
    );
    fx.out_status(
        "past",
        "app",
        DONE,
        epoch - Duration::from_secs(315_619_200),
    );

    let output = fx.list_tasks(&[]);
    let stdout = text(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    let future = lines[0].strip_prefix("future - inactive app=1/1 ").unwrap();

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(lines.len(), 2, "{stdout}");
    assert_eq!(future.len(), CHANGED.len(), "{stdout}");
    assert!(CHANGED < future && future < "2100", "{stdout}");
    assert!(
        [
            "past - inactive app=1/1 1970-01-01T00:00",
            "past - inactive app=1/1 -"
        ]
        .contains(&lines[1]),
        "{stdout}"
    );
}

#[test]
fn list_prints_the_first_64_sessions_of_a_task() {
    let fx = Home::new();
    let sessions: Vec<String> = (0..65).map(|n| format!("s{n:02}")).collect();

    for id in [TASK, "parked"] {
        fx.task(id);
        fs::write(fx.root().join(id).join("report.md"), "# report\n").unwrap();

        for session in &sessions {
            fx.out_status(id, session, DONE, changed());
        }
    }
    fx.out_status("parked", "s64", "a | parked | -\n", changed());

    let output = fx.list_tasks(&[]);
    let counts = sessions[..64]
        .iter()
        .map(|session| format!("{session}=1/1"))
        .collect::<Vec<_>>()
        .join(" ");

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!("demo - done {counts} {CHANGED}\nparked - inactive {counts} {CHANGED}\n")
    );
}

#[test]
fn list_leaves_an_inactive_task_and_its_lock_alone_and_asks_no_tmux() {
    let fx = Home::new();
    let root = fx.root();
    let lock = root.join("demo.state/lock");
    let runtime = fx.run.join("claude-task/demo");

    fx.task(TASK);
    File::create(&lock).unwrap();
    fx.out_status(TASK, "app", DONE, changed());
    fs::write(root.join("demo/report.md"), "# report\n").unwrap();
    fs::create_dir_all(&runtime).unwrap();

    let dirs = [
        root.clone(),
        root.join(TASK),
        root.join("demo.state"),
        root.join("demo.out"),
        root.join("demo.out/app"),
        runtime,
    ];
    let entries = || dirs.iter().map(|dir| root_entries(dir)).collect::<Vec<_>>();
    let before = entries();
    let output = fx.list_tasks(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!("demo - done app=1/1 {CHANGED}\n")
    );
    assert!(tmux_calls(&fx.short).is_empty());
    assert!(Flock::lock(File::open(&lock).unwrap(), FlockArg::LockExclusiveNonblock).is_ok());
    assert_eq!(entries(), before);
}

#[test]
fn list_prints_active_and_inactive_tasks_in_id_order() {
    let fx = Home::new();

    for id in ["alpha", "beta", TASK, "zeta"] {
        fx.task(id);
    }
    fx.out_status("beta", "app", DONE, changed());
    fs::write(fx.root().join("beta/report.md"), "# report\n").unwrap();
    fx.out_status(TASK, "app", "a | working | -\n", changed());
    fx.out_status("zeta", "lib_rs", DONE, changed());

    let _launcher = fx.launcher("beta");
    let sock = fx.sessions(TASK, &["app"], &["app"]);
    let output = fx.list_tasks(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!(
            "alpha - inactive -\nbeta - meta\ndemo - - app\nzeta - inactive lib_rs=1/1 {CHANGED}\n"
        )
    );
    assert_eq!(tmux_calls(&fx.short), [list_call(&sock)]);
}
