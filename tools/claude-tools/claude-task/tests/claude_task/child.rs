use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

use crate::fixture::{Home, TASK, json, task_vars, text};

fn child_record(fx: &Home) -> serde_json::Value {
    let task = format!("{}/{TASK}", fx.root().display());
    let brief = format!("{task}/repos/app/brief-1.md");

    serde_json::json!({
        "task": TASK,
        "slug": "app",
        "repository": fx.repo("projects/app"),
        "brief": brief,
        "claude": fx.base.join("claude"),
        "environment": {
            "CLAUDE_SSH_AGENT": "auto",
            "CLAUDE_SSH_FETCH": "prompt",
            "CLAUDE_HOST_EXEC": "off",
            "CLAUDE_TASK_ROLE": "child",
            "CLAUDE_TASK_DIR": task,
            "CLAUDE_TASK_OUT": format!("{task}.out/app"),
            "CLAUDE_TASK_ADD_DIRS": format!("{task}:{task}.out/app"),
            "CLAUDE_HANDOFF_DIR": format!("{task}.out/app/handoffs"),
            "CLAUDE_HANDOFF_FILE": brief,
            "CLAUDE_BIND_RO": format!("{}:{task}", fx.repo("projects/lib.rs")),
            "CLAUDE_BIND_RW": format!("{task}.out/app"),
        },
    })
}

#[test]
fn child_runs_claude_in_the_repository_with_the_record_environment() {
    let fx = Home::new();
    let record = child_record(&fx);
    let app = fx.repo("projects/app");
    let task = format!("{}/{TASK}", fx.root().display());
    let (out, inbox) = (format!("{task}.out/app"), format!("{task}/repos/app/in"));
    // The task's tmux server may hand on the mode of an earlier launcher.
    let output = fx
        .child_command(&fx.record("app.json", &record))
        .env("CLAUDE_SSH_FETCH", "relay")
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        fx.list("claude-argv"),
        [
            "--permission-mode".to_owned(),
            "auto".into(),
            "--name".into(),
            "demo-app".into(),
            format!(
                "/goal every work package in {task}/repos/app/brief-1.md is committed and \
                 reviewed with passing checks or listed as parked in {out}/status.md, every decision in {out} \
                 has an answer in {inbox}, and {out}/report.md is written; or {inbox}/stop.md \
                 exists"
            ),
        ]
    );

    let env = fx.claude_env();
    let expected: BTreeMap<String, String> =
        serde_json::from_value(record["environment"].clone()).unwrap();

    assert_eq!(task_vars(&env), task_vars(&expected));
    assert_eq!(env["CLAUDE_SSH_AGENT"], "auto");
    assert_eq!(env["CLAUDE_SSH_FETCH"], "prompt");
    assert_eq!(env["CLAUDE_HOST_EXEC"], "off");
    assert_eq!(env["PWD"], app);
    assert_eq!(fx.read("claude-cwd"), format!("{app}\n"));
    assert_eq!(fx.read("claude-umask"), "0022\n");
}

#[test]
fn child_keeps_the_inherited_preset_for_claude() {
    let fx = Home::new();
    let output = fx
        .child_command(&fx.record("app.json", &child_record(&fx)))
        .env("CLAUDE_PRESET", "hetzner")
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(fx.claude_env()["CLAUDE_PRESET"], "hetzner");
}

#[test]
fn a_child_takes_the_preset_of_its_record_for_claude() {
    let fx = Home::new();
    let mut record = child_record(&fx);

    record["environment"]["CLAUDE_PRESET"] = "anthropic".into();

    let output = fx
        .child_command(&fx.record("app.json", &record))
        .env("CLAUDE_PRESET", "hetzner")
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(fx.claude_env()["CLAUDE_PRESET"], "anthropic");
}

#[test]
fn a_named_childs_session_name_carries_the_name() {
    let fx = Home::new();
    let mut record = child_record(&fx);

    record["name"] = "alpha".into();

    let output = fx.child(&fx.record("app.json", &record));

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(fx.list("claude-argv")[2..4], ["--name", "alpha-app (demo)"]);
}

#[test]
fn child_refuses_an_untrusted_record_or_repository() {
    let fx = Home::new();
    let valid = child_record(&fx);
    let with = |field: &str, value: serde_json::Value| {
        let mut record = valid.clone();

        record[field] = value;
        record
    };
    let link = fx.run.join("claude-task").join(TASK).join("link.json");
    let open = fx.record("open.json", &valid);

    fx.record("app.json", &valid);
    symlink("app.json", &link).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o640)).unwrap();

    let alias = fx.repo("projects/alias");
    let nested = fx.repo("projects/alias/inner");

    symlink(fx.repo("projects/app"), &alias).unwrap();

    for (record, message) in [
        (link.clone(), format!("{}: ", link.display())),
        (
            open.clone(),
            format!("{}: not a private file of this user", open.display()),
        ),
        (
            fx.record("extra.json", &with("extra", 1.into())),
            "unknown field `extra`".into(),
        ),
        (
            fx.record("task.json", &with("task", "Bad".into())),
            "invalid task name \"Bad\"".into(),
        ),
        (
            fx.record("name.json", &with("name", "task-x".into())),
            "invalid name \"task-x\"".into(),
        ),
        (
            fx.record("slug.json", &with("slug", "a.b".into())),
            "invalid slug \"a.b\"".into(),
        ),
        (
            fx.record("alias.json", &with("repository", alias.clone().into())),
            format!("invalid repository \"{alias}\""),
        ),
        (
            fx.record("nested.json", &with("repository", nested.clone().into())),
            format!("invalid repository \"{nested}\""),
        ),
    ] {
        let output = fx.child(&record);
        let stderr = text(&output.stderr);

        assert_eq!(output.status.code(), Some(1), "{record:?}");
        assert!(
            stderr.starts_with("claude-task: ") && stderr.contains(&message),
            "{record:?}: {stderr}"
        );
    }
    assert!(!fx.claude_ran());
}

#[test]
fn a_line_sessions_child_reads_its_inbox_and_names_its_session() {
    let fx = Home::new();
    let task = format!("{}/{TASK}", fx.root().display());
    let (out, inbox) = (
        format!("{task}.out/app+api"),
        format!("{task}/repos/app+api/in"),
    );
    let brief = format!("{task}/repos/app+api/brief-1.md");
    let mut record = child_record(&fx);

    record["line"] = "api".into();
    record["brief"] = brief.clone().into();
    record["environment"]["CLAUDE_TASK_OUT"] = out.clone().into();

    let output = fx.child(&fx.record("app+api.json", &record));

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        fx.list("claude-argv")[2..],
        [
            "--name".to_owned(),
            "demo-app+api".into(),
            format!(
                "/goal every work package in {brief} is committed and reviewed with passing \
                 checks or listed as parked in {out}/status.md, every decision in {out} has an answer \
                 in {inbox}, and {out}/report.md is written; or {inbox}/stop.md exists"
            ),
        ]
    );

    record["name"] = "alpha".into();
    fx.child(&fx.record("app+api.json", &record));
    assert_eq!(
        fx.list("claude-argv")[2..4],
        ["--name", "alpha-app+api (demo)"]
    );
}

#[test]
fn a_child_refuses_a_record_with_a_bad_line() {
    let fx = Home::new();

    for line in ["API", "", "a+b", "-a"] {
        let mut record = child_record(&fx);

        record["line"] = line.into();

        let output = fx.child(&fx.record("line.json", &record));

        assert_eq!(output.status.code(), Some(1), "{line}");
        assert_eq!(
            text(&output.stderr),
            format!("claude-task: invalid line {}\n", json(line))
        );
    }
    assert!(!fx.claude_ran());
}
