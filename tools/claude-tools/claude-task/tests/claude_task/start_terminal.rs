use std::fs;
use std::fs::DirBuilder;
use std::os::unix::fs::{DirBuilderExt, symlink};

use serde_json::{Value, json};

use crate::fixture::{
    CLAUDE_TASK, GENERATED, Home, NOT_CONFIRMED, TASK, TMUX_CONF, answered, call_log,
    generated_ids, mode, on_terminal, text, tmux_calls,
};

#[test]
fn start_in_the_private_tmux_sets_the_task_id_for_the_view() {
    let fx = Home::new();
    let root = fx.root();
    let in_pane = |args: &[&str]| {
        let mut command = fx.start_command(args);
        let _ = fs::remove_file(fx.file("task-set"));

        command
            .env("CLAUDE_JAIL_TMUX", "1")
            .env("TMUX", "/run/claude-tmux/1.sock,1,0")
            .env("TMUX_PANE", "%7");
        answered(&mut command, "y\n").wait_with_output().unwrap()
    };
    // The fake tmux marks the call, and the fake launcher and claude note whether it came first.
    let set_first = || (fx.read("cat-task-set"), fx.read("claude-task-set"));
    let yes = ("yes\n".to_owned(), "yes\n".to_owned());
    let task_calls = || -> Vec<Vec<String>> {
        call_log(&fx.file("strip-calls"))
            .into_iter()
            .filter(|call| call.iter().any(|arg| arg == "@task"))
            .collect()
    };
    let set = |id: &str| ["set-option", "-t", "%7", "@task", id].map(String::from);

    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root.join(GENERATED))
        .unwrap();
    symlink(GENERATED, root.join("alpha")).unwrap();

    for args in [vec!["alpha"], vec![GENERATED]] {
        let output = in_pane(&args);

        assert!(output.status.success(), "{}", text(&output.stderr));
        assert_eq!(text(&output.stderr), "", "{args:?}");
        assert_eq!(task_calls().pop(), Some(set(GENERATED).into()), "{args:?}");
        assert_eq!(set_first(), yes, "{args:?}");
    }

    let output = in_pane(&[]);
    let id = generated_ids(&root)
        .into_iter()
        .find(|id| id != GENERATED)
        .unwrap();

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(task_calls(), [set(GENERATED), set(GENERATED), set(&id)]);
    assert_eq!(set_first(), yes);

    let mut config: Value =
        serde_json::from_slice(&fs::read(fx.file("config.json")).unwrap()).unwrap();

    config["tmux"] = json!(fx.base.join("missing-tmux"));
    fs::write(fx.file("config.json"), config.to_string()).unwrap();

    let output = in_pane(&["alpha"]);

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stderr),
        "Warning: the task was not set on the meta session; F12 will not open the child view.\n"
    );
}

#[test]
fn start_on_a_terminal_leaves_the_task_out_of_the_new_session() {
    let fx = Home::new();
    let root = fx.root();

    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root.join(GENERATED))
        .unwrap();
    symlink(GENERATED, root.join("alpha")).unwrap();

    for (args, task) in [(vec!["alpha"], "alpha"), (vec![], ";")] {
        let (code, shown, _) = on_terminal(fx.start_command(&args), "");
        let call = tmux_calls(&fx.short).pop().unwrap();
        let after = call.iter().rposition(|arg| arg == "--").unwrap() + 1;

        assert_eq!((code, shown.as_str()), (Some(0), ""), "{args:?}");
        assert_eq!(call[after], task, "{args:?}");
        assert!(!call.iter().any(|arg| arg == "@task"), "{call:?}");
    }
}

#[test]
fn start_on_a_terminal_runs_again_in_a_private_tmux() {
    let fx = Home::new();
    let (app, lib) = (fx.repo("projects/app"), fx.repo("projects/lib.rs"));
    let handoff = fx.handoffs().join("plan.md").display().to_string();
    let config = fx.file("config.json").display().to_string();
    let exe = fs::canonicalize(CLAUDE_TASK).unwrap().display().to_string();
    let claude_json = fs::read(fx.home.join(".claude.json")).unwrap();

    fs::write(&handoff, "# plan\n").unwrap();

    for from in [vec![], vec!["--from", &handoff]] {
        let (code, shown, pid) = on_terminal(
            fx.start_command(&[&[TASK, &format!("{app}/../lib.rs"), &app], &from[..]].concat()),
            "",
        );
        let sock = fx.run.join(format!("claude-tmux/{pid}.sock"));
        let head = [
            "-u",
            "-S",
            &sock.display().to_string(),
            "-f",
            TMUX_CONF,
            "new-session",
            "-e",
            "CLAUDE_JAIL_TMUX=1",
            "--",
            &exe,
            "start",
            &config,
        ];
        let tmux = fx.base.join("tmux").display().to_string();
        let tail = [
            "--",
            TASK,
            &lib,
            &app,
            ";",
            "set-option",
            "-F",
            "@claude-pane",
            "#{pane_id}",
            ";",
            "set-option",
            "status",
            "on",
            ";",
            "set-option",
            "mouse",
            "on",
            ";",
            "set-option",
            "key-table",
            "meta",
            ";",
            "set-option",
            "@claude-task",
            &exe,
            ";",
            "set-option",
            "@tmux",
            &tmux,
        ];
        let expected: Vec<String> = [&head[..], &from, &tail]
            .concat()
            .iter()
            .map(|arg| arg.to_string())
            .collect();

        assert_eq!((code, shown.as_str()), (Some(0), ""), "{from:?}");
        assert_eq!(tmux_calls(&fx.short), [expected]);
        fs::remove_file(fx.file("tmux-calls")).unwrap();
    }
    assert_eq!(
        fs::read_dir(&fx.run)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>(),
        ["claude-tmux"]
    );
    assert_eq!(mode(fx.run.join("claude-tmux")), 0o700);
    assert!(!fx.home.join(".local").exists());
    assert_eq!(fs::read(fx.home.join(".claude.json")).unwrap(), claude_json);
    assert!(!fx.file("cat-argv").exists());
}

#[test]
fn start_on_a_terminal_without_tmux_exits_127() {
    let fx = Home::new();
    let tmux = fx.base.join("tmux");

    fs::remove_file(&tmux).unwrap();

    let (code, shown, _) = on_terminal(fx.start_command(&[TASK, &fx.repo("projects/app")]), "");

    assert_eq!(code, Some(127), "{shown}");
    assert!(
        shown.ends_with(&format!(
            "claude-task: {}: No such file or directory (os error 2)\n",
            tmux.display()
        )),
        "{shown}"
    );
    assert!(!fx.file("cat-argv").exists());
}

#[test]
fn start_on_a_terminal_inside_the_private_tmux_or_with_dialogs_runs_unwrapped() {
    let fx = Home::new();
    let app = fx.repo("projects/app");
    let mut inside = fx.start_command(&[TASK, &app]);
    let mut dialog = fx.start_command(&[TASK, &app]);

    inside.env("CLAUDE_JAIL_TMUX", "1");
    dialog.env("CLAUDE_PROMPT", "dialog");

    let (code, shown, _) = on_terminal(inside, "y\n");

    assert_eq!(code, Some(0), "{shown}");
    assert!(
        shown.contains("Start the meta orchestrator? [y/N] "),
        "{shown}"
    );
    assert!(fx.file("cat-argv").exists());
    assert!(
        fx.list("cat-env")
            .iter()
            .any(|entry| entry == "CLAUDE_JAIL_TMUX=1")
    );
    assert_eq!(
        fx.claude_env().get("CLAUDE_JAIL_TMUX").map(String::as_str),
        Some("1")
    );

    let (code, shown, _) = on_terminal(dialog, "n\n");

    assert_eq!(code, Some(1), "{shown}");
    assert!(
        shown.contains("Start the meta orchestrator? [y/N] "),
        "{shown}"
    );
    assert!(shown.ends_with(NOT_CONFIRMED), "{shown}");
    assert!(tmux_calls(&fx.short).is_empty());
    assert!(!fx.run.join("claude-tmux").exists());
}

#[test]
fn start_refuses_an_invalid_prompt_mode() {
    let fx = Home::new();
    let output = answered(
        fx.start_command(&[TASK, &fx.repo("projects/app")])
            .env("CLAUDE_PROMPT", "tmux"),
        "y\n",
    )
    .wait_with_output()
    .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"");
    assert_eq!(
        text(&output.stderr),
        "claude-task: CLAUDE_PROMPT or promptMode must be terminal or dialog.\n"
    );
    assert!(!fx.home.join(".local").exists());
}

#[test]
fn a_refusal_on_a_terminal_runs_no_tmux() {
    let fx = Home::new();
    let app = fx.repo("projects/app");
    let missing = fx.handoffs().join("missing.md");
    let semicolon = fx.file("config;");
    let mut separated = fx.command("start");

    let quoted_tmux = fx.base.join("tm'ux");
    let quoted = fx.file("quoted.json");
    let mut config: Value =
        serde_json::from_slice(&fs::read(fx.file("config.json")).unwrap()).unwrap();
    let mut unquotable = fx.command("start");

    fs::copy(fx.file("config.json"), &semicolon).unwrap();
    separated.arg(&semicolon).args([TASK, &app]);
    fs::copy(fx.base.join("tmux"), &quoted_tmux).unwrap();
    config["tmux"] = json!(quoted_tmux);
    fs::write(&quoted, config.to_string()).unwrap();
    unquotable.arg(&quoted).args([TASK, &app]);

    let semi_tmux = fx.base.join("tmux;");
    let semi = fx.file("semi.json");
    let mut tmux_separated = fx.command("start");

    fs::copy(fx.base.join("tmux"), &semi_tmux).unwrap();
    config["tmux"] = json!(semi_tmux);
    fs::write(&semi, config.to_string()).unwrap();
    tmux_separated.arg(&semi).args([TASK, &app]);

    for (command, message) in [
        (
            unquotable,
            format!(
                "\"{}\" holds a ', which would end the quoted word in the F12 key binding's \
                 command; launch with CLAUDE_PROMPT=dialog.",
                quoted_tmux.display()
            ),
        ),
        (
            fx.start_command(&[TASK, &app, "--from", &missing.to_string_lossy()]),
            format!(
                "--from {}: not a regular file named [a-z0-9-]+.md in {}",
                missing.display(),
                fx.handoffs().display()
            ),
        ),
        (
            separated,
            format!(
                "\"{}\" ends in ;, which tmux reads as a command separator; launch with \
                 CLAUDE_PROMPT=dialog.",
                semicolon.display()
            ),
        ),
        (
            tmux_separated,
            format!(
                "\"{}\" ends in ;, which tmux reads as a command separator; launch with \
                 CLAUDE_PROMPT=dialog.",
                semi_tmux.display()
            ),
        ),
    ] {
        let (code, shown, _) = on_terminal(command, "");

        assert_eq!(
            (code, shown),
            (Some(1), format!("claude-task: {message}\n"))
        );
    }
    assert!(tmux_calls(&fx.short).is_empty());
    assert!(!fx.run.join("claude-tmux").exists());
    assert!(!fx.home.join(".local").exists());
}
