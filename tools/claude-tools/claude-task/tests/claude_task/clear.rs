use std::fs;
use std::fs::File;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Output;

use nix::fcntl::{Flock, FlockArg};

use crate::fixture::{
    DONE, GENERATED, Home, TASK, answered_while_open, changed, root_entries, text, tmux_calls,
};

fn clear_call(sock: &str) -> Vec<String> {
    ["-N", "-S", sock, "list-sessions"].map(String::from).into()
}

fn clear_prompt(tasks: &[&str]) -> String {
    let what = match tasks.len() {
        1 => "this task with everything it owns".to_owned(),
        n => format!("these {n} tasks with everything they own"),
    };
    let lines: String = tasks.iter().map(|task| format!("  {task}\n")).collect();

    format!(
        "Finished tasks:\n{lines}Delete {what} (task directory with the final report, state and \
         out directories, name)? Repositories, folder trust and handoffs are kept. [y/N] "
    )
}

fn lock_free(path: &Path) -> bool {
    Flock::lock(File::open(path).unwrap(), FlockArg::LockExclusiveNonblock).is_ok()
}

#[test]
fn clear_deletes_finished_tasks_with_everything_they_own_and_nothing_else() {
    let fx = Home::new();
    let root = fx.root();
    let app = fx.repo("projects/app");
    let handoff = fx.handoffs().join("plan.md");
    let claude_json = fs::read(fx.home.join(".claude.json")).unwrap();

    fs::write(&handoff, "# plan\n").unwrap();
    fx.finished_task(TASK);
    fx.finished_task(GENERATED);
    fs::create_dir(root.join("demo.out/lib_rs")).unwrap();
    symlink(GENERATED, root.join("alpha")).unwrap();

    for id in [TASK, GENERATED] {
        fs::write(root.join(format!("{id}.sock")), "").unwrap();
    }

    let gone = fx.server(GENERATED, "gone");

    fs::create_dir_all(fx.run.join("claude-task/demo")).unwrap();
    fs::write(fx.run.join("claude-task/demo/app.json"), "{}\n").unwrap();

    let (_, output) = answered_while_open(&mut fx.start_command(&["--clear"]), "y\n", |shown| {
        assert_eq!(
            shown,
            clear_prompt(&["demo", &format!("alpha ({GENERATED})")])
        );

        for id in [TASK, GENERATED] {
            assert!(!lock_free(&root.join(format!("{id}.state/lock"))), "{id}");
        }
    });

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        (text(&output.stdout), text(&output.stderr)),
        (
            format!("Deleted demo\nDeleted alpha ({GENERATED})\n").as_str(),
            ""
        )
    );
    // An empty task root leaves the id and the name free.
    assert!(root_entries(&root).is_empty());
    assert!(root_entries(&fx.run.join("claude-task")).is_empty());
    assert_eq!(tmux_calls(&fx.short), [clear_call(&gone)]);
    assert_eq!(fs::read(fx.home.join(".claude.json")).unwrap(), claude_json);
    assert_eq!(fs::read_to_string(&handoff).unwrap(), "# plan\n");
    assert!(Path::new(&app).join(".git/HEAD").is_file());
}

#[test]
fn clear_keeps_unfinished_and_used_tasks_out_of_the_prompt() {
    let fx = Home::new();
    let root = fx.root();
    let lock = |id: &str| root.join(format!("{id}.state/lock"));

    for id in ["done", "listed", "locked", "lockless", "slow"] {
        fx.finished_task(id);
    }
    fx.task("unfinished");
    fx.out_status("unfinished", "app", "a | working | -\n", changed());
    fs::write(root.join("unfinished/report.md"), "# report\n").unwrap();
    fs::remove_file(lock("lockless")).unwrap();

    let _launchers = [fx.launcher("locked"), fx.launcher("unfinished")];
    let calls = [
        fx.sessions("listed", &["0"], &[]),
        fx.server("slow", "hang"),
    ];

    fx.sessions("unfinished", &["app"], &["app"]);

    let (shown, output) =
        answered_while_open(&mut fx.start_command(&["--clear"]), "y\n", |shown| {
            assert_eq!(
                shown,
                format!(
                    "Kept listed: in use\nKept locked: in use\nKept lockless: in use\n\
                     Kept slow: in use\n{}",
                    clear_prompt(&["done"])
                )
            );
            assert!(!lock_free(&lock("done")));

            for id in ["listed", "slow"] {
                assert!(lock_free(&lock(id)), "{id}");
            }
        });

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        (text(&output.stdout), text(&output.stderr)),
        ("Deleted done\n", "")
    );
    assert!(!shown.contains("unfinished"));
    assert_eq!(tmux_calls(&fx.short), calls.map(|sock| clear_call(&sock)));
    assert!(!lock("lockless").exists());

    for id in ["listed", "locked", "lockless", "slow", "unfinished"] {
        for suffix in ["", ".state", ".out/app/status.md"] {
            assert!(root.join(format!("{id}{suffix}")).exists(), "{id}{suffix}");
        }
    }
    assert!(!root.join("done").exists() && !root.join("done.state").exists());
}

#[test]
fn clear_keeps_a_named_task_in_use_under_its_name_and_id() {
    let fx = Home::new();

    fx.finished_task(GENERATED);
    symlink(GENERATED, fx.root().join("alpha")).unwrap();

    let _launcher = fx.launcher(GENERATED);
    let output = fx.clear_tasks("y\n");

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!("Kept alpha ({GENERATED}): in use\nNo finished task to clear.\n")
    );
}

#[test]
fn a_repeated_clear_removes_what_an_interrupted_one_left() {
    let fx = Home::new();
    let root = fx.root();

    for id in ["half", "rest"] {
        fx.task(id);
        File::create(root.join(format!("{id}.state/lock"))).unwrap();
        fs::write(root.join(format!("{id}.state/clearing")), "").unwrap();
    }
    fs::remove_dir(root.join("rest")).unwrap();

    assert_eq!(text(&fx.list_tasks(&[]).stdout), "half - done -\n");

    let output = fx.clear_tasks("y\n");

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!(
            "{}Deleted half\nDeleted rest\n",
            clear_prompt(&["half", "rest"])
        )
    );
    assert!(root_entries(&root).is_empty());
}

#[test]
fn a_start_removes_the_clear_marker_so_the_task_is_no_longer_finished() {
    let fx = Home::new();
    let root = fx.root();
    let app = fx.repo("projects/app");

    fx.task(TASK);

    for dir in [root.clone(), root.join("demo.state")] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(root.join("demo.state/clearing"), "").unwrap();
    assert_eq!(text(&fx.list_tasks(&[]).stdout), "demo - done -\n");

    let output = fx.start(&[TASK, &app], "y\n");

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(!root.join("demo.state/clearing").exists());

    let output = fx.clear_tasks("y\n");

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "No finished task to clear.\n");
    assert!(root.join(TASK).is_dir());
}

#[test]
fn clear_follows_no_symlink() {
    let fx = Home::new();
    let root = fx.root();
    let elsewhere = fx.file("elsewhere");
    let target = fx.file("target");

    for dir in [&elsewhere, &target] {
        fs::create_dir_all(dir.join("app")).unwrap();
        fs::write(dir.join("keep"), "").unwrap();
    }
    fx.finished_task(TASK);
    symlink(&elsewhere, root.join("demo/link")).unwrap();
    symlink(&elsewhere, root.join("demo.out/app/link")).unwrap();
    fx.task("other");
    fs::write(root.join("other/report.md"), "# report\n").unwrap();
    File::create(root.join("other.state/lock")).unwrap();
    fs::write(root.join("other.state/clearing"), "").unwrap();
    symlink(&target, root.join("other.out")).unwrap();

    let output = fx.clear_tasks("y\n");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        (text(&output.stdout), text(&output.stderr)),
        (
            format!("{}Deleted demo\n", clear_prompt(&["demo", "other"])).as_str(),
            "claude-task: other: other.out: not a directory; run claude-meta --clear again\n"
        )
    );
    assert_eq!(root_entries(&root), ["other", "other.out", "other.state"]);
    assert_eq!(root_entries(&elsewhere), ["app", "keep"]);
    assert_eq!(root_entries(&target), ["app", "keep"]);
}

#[test]
fn clear_deletes_nothing_without_a_yes() {
    let fx = Home::new();
    let root = fx.root();
    let entries = || {
        [
            root.clone(),
            root.join("demo.state"),
            root.join("demo.out/app"),
        ]
        .map(|dir| root_entries(&dir))
    };

    fx.finished_task(TASK);

    let before = entries();

    for answer in ["n\n", "\n", ""] {
        let output = fx.clear_tasks(answer);

        assert_eq!(output.status.code(), Some(1), "{answer:?}");
        assert_eq!(
            (text(&output.stdout), text(&output.stderr)),
            (
                clear_prompt(&["demo"]).as_str(),
                "claude-task: not confirmed; nothing was deleted\n"
            ),
            "{answer:?}"
        );
        assert_eq!(entries(), before, "{answer:?}");
        assert!(lock_free(&root.join("demo.state/lock")));
    }
}

#[test]
fn clear_without_a_finished_task_asks_nothing() {
    let fx = Home::new();
    let nothing = |output: Output| {
        assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
        assert_eq!(
            (text(&output.stdout), text(&output.stderr)),
            ("No finished task to clear.\n", "")
        );
    };

    nothing(fx.clear_tasks(""));
    assert!(!fx.home.join(".local").exists());

    fx.task(TASK);
    fx.out_status(TASK, "app", "a | parked | -\n", changed());
    fs::write(fx.root().join("demo/report.md"), "# report\n").unwrap();
    nothing(fx.clear_tasks(""));
    assert_eq!(root_entries(&fx.root()), ["demo", "demo.out", "demo.state"]);
    assert!(root_entries(&fx.root().join("demo.state")).is_empty());
}

#[test]
fn clear_shows_nothing_a_session_wrote() {
    let fx = Home::new();
    let root = fx.root();

    fx.finished_task(TASK);
    fx.out_status(
        TASK,
        "pkg",
        "\x1b[2J | done | -\nSECRET | done | \x1b]0;t\x07\n",
        changed(),
    );

    for name in ["a.b", "\x1b[31mred"] {
        fx.out_status(TASK, name, DONE, changed());
    }
    fs::write(root.join("demo/report.md"), "REPORT \x1b[2J\n").unwrap();

    let output = fx.clear_tasks("y\n");

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        (text(&output.stdout), text(&output.stderr)),
        (
            format!("{}Deleted demo\n", clear_prompt(&["demo"])).as_str(),
            ""
        )
    );
}

#[test]
fn a_failed_removal_keeps_the_task_done_for_a_second_clear() {
    let fx = Home::new();
    let root = fx.root();
    let locked = root.join("demo.out/app/locked");

    fx.finished_task(TASK);
    fs::create_dir(&locked).unwrap();
    fs::write(locked.join("file"), "").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();

    let output = fx.clear_tasks("y\n");

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        (text(&output.stdout), text(&output.stderr)),
        (
            clear_prompt(&["demo"]).as_str(),
            "claude-task: demo: demo.out: Permission denied (os error 13); run claude-meta \
             --clear again\n"
        )
    );
    assert!(text(&fx.list_tasks(&[]).stdout).starts_with("demo - done "));

    let output = fx.clear_tasks("y\n");

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!("{}Deleted demo\n", clear_prompt(&["demo"]))
    );
    assert!(root_entries(&root).is_empty());
}

#[test]
fn clear_with_a_task_a_repository_a_handoff_or_list_is_refused() {
    let fx = Home::new();
    let app = fx.repo("projects/app");
    let handoff = fx.handoffs().join("plan.md").display().to_string();

    fs::write(&handoff, "# plan\n").unwrap();

    for args in [
        vec![TASK],
        vec![app.as_str()],
        vec![TASK, app.as_str()],
        vec!["--from", &handoff],
        vec!["--list"],
    ] {
        let output = fx.start(&[&["--clear"], &args[..]].concat(), "y\n");
        let stderr = text(&output.stderr);

        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert_eq!(text(&output.stdout), "", "{args:?}");
        assert!(stderr.contains("cannot be used with"), "{args:?}: {stderr}");
    }
    assert!(!fx.home.join(".local").exists());
    assert!(tmux_calls(&fx.short).is_empty());
}
