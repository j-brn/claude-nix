use std::fs;

use serde_json::json;

use crate::fixture::{Home, TASK, text, tmux_calls};

#[test]
fn view_attaches_to_the_session_on_the_task_server_without_tmux_in_its_environment() {
    let fx = Home::new();
    let sock = fx.run.join("claude-task/demo/tmux.sock");
    let output = fx
        .command("view")
        .arg("--tmux")
        .arg(fx.base.join("tmux"))
        .arg(TASK)
        .arg("app+api")
        .env("TMUX", "/run/claude-tmux/1.sock,1,0")
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        tmux_calls(&fx.short),
        [[
            "-N",
            "-S",
            &sock.display().to_string(),
            "attach",
            "-t",
            "=app+api"
        ]
        .map(String::from)]
    );
    assert_eq!(
        fs::read_to_string(fx.file("attach-tmux")).unwrap(),
        "unset\n"
    );
}

#[test]
fn view_passes_the_outer_server_on_under_another_name() {
    let outer = "/run/claude-tmux/1.sock,1,0";

    for (tmux, passed) in [(Some(outer), outer), (None, "unset")] {
        let fx = Home::new();
        let mut view = fx.command("view");

        view.arg("--tmux")
            .arg(fx.base.join("tmux"))
            .arg(TASK)
            .arg("app+api")
            .env_remove("TMUX")
            .envs(tmux.map(|tmux| ("TMUX", tmux)))
            .env("CLAUDE_COPY_TMUX", "/inherited.sock,2,0");

        let output = view.output().unwrap();

        assert!(output.status.success(), "{}", text(&output.stderr));
        assert_eq!(fx.read("attach-copy-tmux"), format!("{passed}\n"));
    }
}

#[test]
fn view_refuses_a_bad_task_name_or_session() {
    let fx = Home::new();
    let refused = |task: &str, session: &str| {
        let output = fx
            .command("view")
            .arg("--tmux")
            .arg(fx.base.join("tmux"))
            .arg("--")
            .arg(task)
            .arg(session)
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(1), "{task} {session}");
        text(&output.stderr).to_owned()
    };

    for task in ["Bad", "../demo", "-a", ""] {
        assert_eq!(
            refused(task, "app"),
            format!("claude-task: invalid task name {}\n", json!(task))
        );
    }
    for session in [
        "app+",
        "+api",
        "app+API",
        "-t",
        "",
        "x#[fg=red]",
        "app:1",
        "app\n",
    ] {
        assert_eq!(
            refused(TASK, session),
            format!("claude-task: invalid session {}\n", json!(session))
        );
    }
    assert!(tmux_calls(&fx.short).is_empty());
}
