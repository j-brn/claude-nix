use std::fs;
use std::os::unix::fs::symlink;

use crate::fixture::{GENERATED, Home, TASK, json, text, tmux_calls};

#[test]
fn attach_runs_tmux_on_the_task_socket() {
    let fx = Home::new();
    let sock = fx
        .run
        .join("claude-task/demo/tmux.sock")
        .display()
        .to_string();
    let head = ["-N", "-S", &sock];

    fs::create_dir_all(fx.run.join("claude-task/demo")).unwrap();
    fs::write(&sock, "").unwrap();

    for slug in [Some("lib_rs"), None] {
        let output = fx
            .command("attach")
            .arg(fx.file("config.json"))
            .arg(TASK)
            .args(slug)
            .output()
            .unwrap();

        assert!(output.status.success(), "{}", text(&output.stderr));
    }
    assert_eq!(
        tmux_calls(&fx.short),
        [
            [&head[..], &["attach", "-t", "=lib_rs"]].concat(),
            [&head[..], &["list-sessions"]].concat(),
        ]
        .map(|call| call.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    );
}

#[test]
fn attach_reports_a_task_without_a_child_session() {
    let fx = Home::new();
    let output = fx
        .command("attach")
        .arg(fx.file("config.json"))
        .arg(TASK)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        text(&output.stderr),
        "claude-task: task demo has no child session running\n"
    );
    assert!(tmux_calls(&fx.short).is_empty());
}

#[test]
fn attach_refuses_bad_names() {
    let fx = Home::new();

    for (args, message) in [
        (["Bad", "app"], "invalid task name \"Bad\""),
        ([TASK, "a.b"], "invalid slug \"a.b\""),
        ([TASK, "=app"], "invalid slug \"=app\""),
    ] {
        let output = fx
            .command("attach")
            .arg(fx.file("config.json"))
            .args(args)
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(text(&output.stderr), format!("claude-task: {message}\n"));
    }
    assert!(tmux_calls(&fx.short).is_empty());
}

#[test]
fn attach_resolves_a_name_to_its_task() {
    let fx = Home::new();
    let root = fx.root();
    let dir = fx.run.join(format!("claude-task/{GENERATED}"));
    let sock = dir.join("tmux.sock").display().to_string();

    fs::create_dir_all(root.join(GENERATED)).unwrap();
    symlink(GENERATED, root.join("alpha")).unwrap();
    symlink("task-1211-1031", root.join("ghost")).unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::write(&sock, "").unwrap();

    let attach = |task: &str| {
        fx.command("attach")
            .arg(fx.file("config.json"))
            .args([task, "app"])
            .output()
            .unwrap()
    };
    let shown: Vec<String> = ["alpha", GENERATED]
        .map(|task| {
            let output = attach(task);

            assert!(output.status.success(), "{}", text(&output.stderr));
            text(&output.stdout).to_owned()
        })
        .into();

    assert_eq!(
        shown,
        [format!("Task: alpha ({GENERATED})\n"), String::new()]
    );
    assert_eq!(
        tmux_calls(&fx.short),
        vec![["-N", "-S", &sock, "attach", "-t", "=app"].map(String::from); 2]
    );

    fs::remove_file(&sock).unwrap();

    let output = attach("alpha");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"");
    assert_eq!(
        text(&output.stderr),
        format!("claude-task: task alpha ({GENERATED}) has no child session running\n")
    );

    let output = attach("ghost");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        text(&output.stderr),
        "claude-task: task \"ghost\": the link target is not a task directory\n"
    );
}

#[test]
fn attach_and_list_take_a_session_slug() {
    let fx = Home::new();

    fx.task(TASK);

    let sock = fx.sessions(
        TASK,
        &["app", "app+api", "app+API", "app+", "+api", "0"],
        &["app", "app+api", "app+API", "app+", "+api"],
    );
    let output = fx.list_tasks(&[]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "demo - - app app+api\n");

    let attach = |session: &str| {
        fx.command("attach")
            .arg(fx.file("config.json"))
            .args([TASK, session])
            .output()
            .unwrap()
    };
    let output = attach("app+api");

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        tmux_calls(&fx.short).last().unwrap(),
        &["-N", "-S", &sock, "attach", "-t", "=app+api"].map(String::from)
    );

    for bad in ["app+", "+api", "app+API", "app+api+x"] {
        let output = attach(bad);

        assert_eq!(output.status.code(), Some(1), "{bad}");
        assert_eq!(
            text(&output.stderr),
            format!("claude-task: invalid slug {}\n", json(bad))
        );
    }
    assert_eq!(tmux_calls(&fx.short).len(), 2);
}
