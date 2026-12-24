use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

use crate::fixture::{Home, NOT_CONFIRMED, TASK, answered, text};

fn notice(fx: &Home) -> String {
    format!(
        "Notice: folder trust could not be checked or recorded, since {}/.claude.json is missing, \
         not a writable regular file of this user with a single link or not a JSON object.\n",
        fx.home.display()
    )
}

#[test]
fn folder_trust_is_checked_in_claude_json() {
    let fx = Home::new();
    let (app, lib) = (fx.repo("projects/app"), fx.repo("projects/lib.rs"));
    let task = format!("{}/{TASK}", fx.root().display());
    let claude_json = fx.home.join(".claude.json");
    let notice = notice(&fx);
    let listed = |paths: &[&str]| {
        let lines: String = paths.iter().map(|path| format!("  {path}\n")).collect();

        format!(
            "Folder trust will be recorded in {} for:\n{lines}",
            claude_json.display()
        )
    };
    let printed = || {
        let before = fs::read(&claude_json).ok();
        let output = fx.start(&[TASK, &app, &lib], "n\n");

        assert_eq!(fs::read(&claude_json).ok(), before);

        let block = text(&output.stdout)
            .strip_prefix(&format!(
                "Task directory: {task}\nRepositories:\n  app  {app}\n  lib_rs  {lib}\n"
            ))
            .and_then(|rest| rest.strip_suffix("Start the meta orchestrator? [y/N] "))
            .unwrap()
            .to_owned();
        let stderr = text(&output.stderr).strip_suffix(NOT_CONFIRMED).unwrap();

        (block, stderr.to_owned())
    };

    let out = format!("{task}.out");
    let (out_app, out_lib) = (format!("{out}/app"), format!("{out}/lib_rs"));

    fx.trust(&[("app", true), ("lib.rs", false)]);
    assert_eq!(
        printed(),
        (
            listed(&[&lib, &task, &out, &out_app, &out_lib]),
            String::new()
        )
    );
    fx.trust(&[("app", true)]);
    assert_eq!(
        printed(),
        (
            listed(&[&lib, &task, &out, &out_app, &out_lib]),
            String::new()
        )
    );

    let mut trusted = serde_json::json!({});

    for dir in [&app, &lib, &task, &out, &out_app, &out_lib] {
        trusted["projects"][dir.as_str()]["hasTrustDialogAccepted"] = true.into();
    }
    fs::write(&claude_json, trusted.to_string()).unwrap();
    assert_eq!(printed(), (String::new(), String::new()));

    trusted["projects"][out_lib.as_str()]["hasTrustDialogAccepted"] = false.into();
    fs::write(&claude_json, trusted.to_string()).unwrap();
    assert_eq!(printed(), (listed(&[&out_lib]), String::new()));
    trusted["projects"][out_lib.as_str()]["hasTrustDialogAccepted"] = true.into();

    fs::write(&claude_json, r#"{"numStartups":3}"#).unwrap();
    assert_eq!(
        printed(),
        (
            listed(&[&app, &lib, &task, &out, &out_app, &out_lib]),
            String::new()
        )
    );

    for unusable in [r#"{"projects":"#, "[]"] {
        fs::write(&claude_json, unusable).unwrap();
        assert_eq!(printed(), (String::new(), notice.clone()), "{unusable}");
    }

    let linked = fx.home.join("linked.json");

    fs::write(&claude_json, trusted.to_string()).unwrap();
    fs::hard_link(&claude_json, &linked).unwrap();
    assert_eq!(printed(), (String::new(), notice.clone()));
    fs::remove_file(&linked).unwrap();

    fs::remove_file(&claude_json).unwrap();
    assert_eq!(printed(), (String::new(), notice.clone()));

    fx.trust(&[("app", true), ("lib.rs", true)]);
    fs::rename(&claude_json, fx.home.join("trusted.json")).unwrap();
    symlink("trusted.json", &claude_json).unwrap();
    assert_eq!(printed(), (String::new(), notice));
}

#[test]
fn a_confirmed_start_records_folder_trust_in_place() {
    let fx = Home::new();
    let (app, lib) = (fx.repo("projects/app"), fx.repo("projects/lib.rs"));
    let task = format!("{}/{TASK}", fx.root().display());
    let claude_json = fx.home.join(".claude.json");
    let mut original = serde_json::json!({
        "numStartups": 3,
        "someNewField": { "nested": [1, "two", null, false] },
        "costs": [0.1, 0.30000000000000004, 0.4867232918571523, 1.7976931348623157e308, 5e-324],
    });

    original["projects"][app.as_str()] = serde_json::json!({
        "hasTrustDialogAccepted": false,
        "allowedTools": ["Bash"],
        "lastCost": 0.012345678901234568,
    });
    // Trailing whitespace makes the file longer than its rewrite, which must truncate it.
    fs::write(
        &claude_json,
        serde_json::to_string_pretty(&original).unwrap() + &" \n".repeat(2048),
    )
    .unwrap();
    fs::set_permissions(&claude_json, fs::Permissions::from_mode(0o640)).unwrap();

    let before = fs::metadata(&claude_json).unwrap();
    let output = fx.start(&[TASK, &app, &lib], "y\n");

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stderr), "");
    assert!(fx.claude_ran());

    let mut expected = original;
    let out = format!("{task}.out");

    for dir in [
        &app,
        &lib,
        &task,
        &out,
        &format!("{out}/app"),
        &format!("{out}/lib_rs"),
    ] {
        expected["projects"][dir.as_str()]["hasTrustDialogAccepted"] = true.into();
    }

    let written = fs::read(&claude_json).unwrap();
    let after = fs::metadata(&claude_json).unwrap();

    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&written).unwrap(),
        expected
    );
    assert_eq!(written, serde_json::to_vec_pretty(&expected).unwrap());
    assert_eq!((after.ino(), after.mode()), (before.ino(), before.mode()));

    let again = fx.start(&[TASK, &app, &lib], "y\n");

    assert!(again.status.success(), "{}", text(&again.stderr));
    assert!(!text(&again.stdout).contains("Folder trust"));
    assert_eq!(fs::read(&claude_json).unwrap(), written);
}

#[test]
fn an_oversized_rewrite_is_not_recorded() {
    let fx = Home::new();
    let app = fx.repo("projects/app");
    let claude_json = fx.home.join(".claude.json");
    // Pretty-printing indents each of these zeros by about 200 spaces, past the 16 MiB cap.
    let nested = format!(
        "{{\"deep\":{}0{}{}}}",
        "[".repeat(100),
        ",0".repeat(99_999),
        "]".repeat(100)
    );

    fs::write(&claude_json, &nested).unwrap();

    let output = fx.start(&[TASK, &app], "y\n");

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stderr),
        format!(
            "Warning: folder trust was not recorded ({}: pretty-printed it would exceed 16777216 \
             bytes); a session may stop at the folder-trust dialog.\n",
            claude_json.display()
        )
    );
    assert_eq!(fs::read_to_string(&claude_json).unwrap(), nested);
    assert!(fx.claude_ran());
}

#[test]
fn a_task_directory_reached_through_a_symlink_is_not_recorded() {
    let fx = Home::new();
    let (app, lib) = (fx.repo("projects/app"), fx.repo("projects/lib.rs"));
    let link = fx.short.join("link");
    let task = format!("{}/.local/state/claude-task/{TASK}", link.display());
    let claude_json = fx.home.join(".claude.json");

    symlink("home", &link).unwrap();
    fx.trust(&[("app", true)]);

    let output = answered(
        fx.start_command(&[TASK, &app, &lib]).env("HOME", &link),
        "y\n",
    )
    .wait_with_output()
    .unwrap();

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(
        text(&output.stdout).contains(&format!(
            "  {lib}\n  {task}\n  {task}.out\n  {task}.out/app\n  {task}.out/lib_rs\n"
        )),
        "{}",
        text(&output.stdout)
    );
    assert_eq!(
        text(&output.stderr),
        format!(
            "Warning: folder trust was not recorded for the task directory and its out \
             directories, since it resolves to {}/{TASK}; the meta orchestrator and its children \
             may stop at the folder-trust dialog.\n",
            fx.root().display()
        )
    );

    let state: serde_json::Value =
        serde_json::from_slice(&fs::read(&claude_json).unwrap()).unwrap();
    let projects = state["projects"].as_object().unwrap();

    assert_eq!(
        projects.keys().collect::<Vec<_>>(),
        [&app, &lib],
        "{projects:?}"
    );
    assert_eq!(projects[&lib]["hasTrustDialogAccepted"], true);
}

#[test]
fn a_projects_value_that_is_not_an_object_is_not_recorded() {
    for broken in ["projects", "project"] {
        let fx = Home::new();
        let app = fx.repo("projects/app");
        let claude_json = fx.home.join(".claude.json");
        let mut state = serde_json::json!({ "numStartups": 3 });
        let reason = if broken == "projects" {
            state["projects"] = serde_json::json!([&app]);
            "projects is not an object".to_owned()
        } else {
            state["projects"][app.as_str()] = 1.into();
            format!("project \"{app}\" is not an object")
        };

        fs::write(&claude_json, state.to_string()).unwrap();

        let output = fx.start(&[TASK, &app], "y\n");

        assert!(
            output.status.success(),
            "{broken}: {}",
            text(&output.stderr)
        );
        assert_eq!(
            text(&output.stderr),
            format!(
                "Warning: folder trust was not recorded ({}: {reason}); a session may stop at \
                 the folder-trust dialog.\n",
                claude_json.display()
            ),
            "{broken}"
        );
        assert_eq!(fs::read_to_string(&claude_json).unwrap(), state.to_string());
        assert!(fx.claude_ran(), "{broken}");
    }
}
