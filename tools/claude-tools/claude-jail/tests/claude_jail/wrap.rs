use std::fs::{self, DirBuilder};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::process;

use crate::fixture::{CLAUDE_JAIL, Launch, NOT_A_REPOSITORY, UNSET_ENV, fake, property};

/// Runs the pane's command itself, with the variables tmux would give it.
const RUNNING_TMUX: &str = r#"#!/bin/sh
env > '@base@/tmux.env'
while [ "$1" != -- ]; do
  [ "$1" != -e ] || export "$2"
  shift
done
exec "$2" "$3"
"#;

#[test]
fn inner_run_takes_the_arguments_from_the_file() {
    let mut f = Launch::new();
    let dir = f.tmux_dir();
    let file = dir.join("4242.args");
    let server = format!("{},4243,0", dir.join("4242.sock").display());

    fs::remove_dir_all(f.repo.join(".git")).unwrap();
    DirBuilder::new().mode(0o700).create(&dir).unwrap();
    fs::write(&file, "-p\0x ; y\0\0").unwrap();
    f.args = vec!["own"];
    f.config["passEnv"] =
        serde_json::json!(["JAIL_PASSED", "TMUX", "TMUX_PANE", "CLAUDE_PROMPT_DISPLAY"]);
    f.config["env"] = serde_json::json!({
        "JAIL_SET": "1",
        "CLAUDE_JAIL_TMUX": "1",
        "CLAUDE_JAIL_DIR": "/",
        "CLAUDE_JAIL_ARGS": "x",
        "CLAUDE_PROMPT_ORIGIN": "x",
    });
    f.set("CLAUDE_PROMPT_DISPLAY", Some("/run/display"));
    f.set("CLAUDE_JAIL_TMUX", Some("1"));
    f.set("CLAUDE_JAIL_ARGS", file.to_str());
    f.set("TMUX", Some(&server));
    f.set("TMUX_PANE", Some("%0"));

    assert_eq!(
        f.run(),
        (Some(7), NOT_A_REPOSITORY.into()),
        "{}",
        f.read("stderr")
    );

    let argv = f.run_argv();
    let setsid = f.base.join("setsid").display().to_string();
    let tmux = format!(" --tmux {} ", f.tmux.path().display());
    let helpers = f.helpers();

    assert!(
        argv.ends_with(&[
            "--".into(),
            setsid,
            "--ctty".into(),
            "/store/claude".into(),
            "-p".into(),
            "x ; y".into(),
            String::new(),
        ]),
        "{argv:?}"
    );
    assert!(!file.exists());
    assert!(
        argv.windows(2).any(|pair| pair
            == [
                "-p",
                "UnsetEnvironment=TMUX TMUX_PANE CLAUDE_JAIL_TMUX CLAUDE_JAIL_DIR \
                 CLAUDE_PROMPT_DISPLAY CLAUDE_PROMPT_ORIGIN CLAUDE_JAIL_ARGS"
            ]),
        "{argv:?}"
    );
    assert!(
        !argv.iter().any(|arg| UNSET_ENV
            .iter()
            .any(|name| arg.starts_with(&format!("{name}=")))),
        "{argv:?}"
    );
    assert_eq!(helpers.len(), 2, "{helpers:?}");
    assert!(
        helpers.iter().all(|(_, helper)| helper.contains(&tmux)),
        "{helpers:?}"
    );
    assert_eq!(f.read("cat.env"), format!("{server}\n%0\n1\nunset\n"));
    assert!(f.tmux.calls().is_empty());
}

#[test]
fn dialog_prompts_keep_tmux_from_the_helpers() {
    let mut f = Launch::new();

    f.set("CLAUDE_PROMPT", Some("dialog"));

    assert_eq!(f.run(), (Some(7), String::new()), "{}", f.read("stderr"));

    let helpers = f.helpers();

    assert_eq!(helpers.len(), 2, "{helpers:?}");
    assert!(
        !helpers.iter().any(|(_, helper)| helper.contains("--tmux")),
        "{helpers:?}"
    );
}

#[test]
fn terminal_session_runs_again_in_a_private_tmux_server() {
    let f = Launch::new();

    fs::remove_dir_all(f.repo.join(".git")).unwrap();

    let (_, shown, pid) = f.run_on_terminal();
    let dir = f.tmux_dir();
    let file = dir.join(format!("{pid}.args"));

    assert!(!shown.contains(NOT_A_REPOSITORY), "{shown}");
    assert_eq!(
        f.tmux.calls(),
        [[
            "-u".into(),
            "-S".into(),
            format!("{}/{pid}.sock", dir.display()),
            "-f".into(),
            "/store/tmux.conf".into(),
            "new-session".into(),
            "-e".into(),
            "CLAUDE_JAIL_TMUX=1".into(),
            "-e".into(),
            format!("CLAUDE_JAIL_DIR={}", f.cwd.display()),
            "-e".into(),
            format!("CLAUDE_JAIL_ARGS={}", file.display()),
            "--".into(),
            fs::canonicalize(CLAUDE_JAIL).unwrap().display().to_string(),
            f.base.join("config.json").display().to_string(),
            ";".into(),
            "set-option".into(),
            "-F".into(),
            "@claude-pane".into(),
            "#{pane_id}".into(),
            ";".into(),
            "set-option".into(),
            "@claude-name".into(),
            "sub".into(),
            ";".into(),
            "set-option".into(),
            "mouse".into(),
            "on".into(),
        ]],
        "{shown}"
    );
    assert_eq!(fs::read(&file).unwrap(), b"--resume\0a b\0");
    assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
    assert!(f.run_argv().is_empty());
    assert!(f.helpers().is_empty());
}

#[test]
fn a_library_path_reaches_only_the_jail_and_only_when_it_is_passed() {
    let mut f = Launch::new();

    f.config["tmux"] = serde_json::json!(fake(&f.base, "running-tmux", RUNNING_TMUX));
    f.config["passEnv"] = serde_json::json!(["LD_LIBRARY_PATH", "LD_UNSET"]);
    f.set("LD_LIBRARY_PATH", Some("/none"));
    f.set("LD_NOT_PASSED", Some("1"));

    let (code, shown, _) = f.run_on_terminal();
    let tmux_env = f.read("tmux.env");
    let argv = f.run_argv();

    assert_eq!(code, Some(7), "{shown}");
    assert!(
        !tmux_env.is_empty() && !tmux_env.lines().any(|var| var.starts_with("LD_")),
        "{tmux_env}"
    );
    assert_eq!(f.helpers().len(), 2);
    assert!(!f.read("systemctl.log").is_empty());
    assert_eq!(f.read("ld.log"), "");
    assert_eq!(property(&argv, "LD_LIBRARY_PATH"), "/none");
    assert_eq!(property(&argv, "LD_UNSET"), "");
    assert!(!argv.join("\n").contains("LD_NOT_PASSED"), "{argv:?}");
}

#[test]
fn a_root_below_a_repository_is_named_after_both() {
    let name = |f: &Launch| {
        let (_, shown, _) = f.run_on_terminal();
        let call = f.tmux.calls().pop().expect(&shown);
        let option = call.iter().position(|arg| arg == "@claude-name").unwrap();

        call[option + 1].clone()
    };
    let mut f = Launch::new();
    let other = f.home.join("other/.git/worktrees/one");
    let inside = f.repo.join("lines/wt");
    let outside = f.home.join("wt");

    // From a directory below the root.
    assert_eq!(name(&f), "repo");

    fs::create_dir_all(&other).unwrap();

    for worktree in [&inside, &outside] {
        fs::create_dir_all(worktree).unwrap();
        // Names another repository, as a jail could write it.
        fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", other.display()),
        )
        .unwrap();
    }

    f.cwd = inside;
    assert_eq!(name(&f), "repo/wt");
    // A jail in the repository can create this one.
    fs::create_dir(f.repo.join("lines/.git")).unwrap();
    assert_eq!(name(&f), "repo/wt");
    fs::create_dir(f.home.join(".git")).unwrap();
    assert_eq!(name(&f), "repo/wt");
    f.cwd = outside;
    assert_eq!(name(&f), "wt");

    // A repository of its own, named like another one.
    f.cwd = f.repo.join("other");
    fs::create_dir_all(f.cwd.join(".git")).unwrap();
    fs::write(f.cwd.join(".git/HEAD"), "").unwrap();
    assert_eq!(name(&f), "repo/other");
}

#[test]
fn terminal_session_stays_unwrapped_for_dialogs_or_a_marker() {
    let variants: [fn(&mut Launch); 3] = [
        |f| f.config["promptMode"] = serde_json::json!("dialog"),
        |f| f.set("CLAUDE_JAIL_TMUX", Some("1")),
        |f| {
            f.cwd = f.repo.clone();
            f.set("CLAUDE_HOST_EXEC", Some("off"));
            f.set("CLAUDE_TASK_ROLE", Some("child"));
            f.set("CLAUDE_BIND_RO", f.task.join("t").to_str());
            f.set("CLAUDE_JAIL_TMUX", Some("1"));
        },
    ];

    for variant in variants {
        let mut f = Launch::new();

        variant(&mut f);

        let (code, shown, _) = f.run_on_terminal();

        assert_eq!(code, Some(7), "{shown}");
        assert!(f.tmux.calls().is_empty());
        assert!(!f.tmux_dir().exists());
        assert!(!f.run_argv().is_empty());
    }
}

#[test]
fn terminal_child_without_the_marker_runs_again_in_tmux() {
    let mut f = Launch::new();

    f.cwd = f.repo.clone();
    f.set("CLAUDE_HOST_EXEC", Some("off"));
    f.set("CLAUDE_TASK_ROLE", Some("child"));
    f.set("CLAUDE_BIND_RO", f.task.join("t").to_str());

    let (_, shown, _) = f.run_on_terminal();
    let calls = f.tmux.calls();

    assert_eq!(calls.len(), 1, "{shown}");
    assert!(
        calls[0].contains(&"CLAUDE_JAIL_TMUX=1".to_string()),
        "{calls:?}"
    );
    assert!(f.run_argv().is_empty());
}

#[test]
fn terminal_session_shows_a_refusal_before_the_wrap() {
    let mut f = Launch::new();

    f.set("CLAUDE_HOST_EXEC", Some("bogus"));

    let (code, shown, _) = f.run_on_terminal();

    assert_eq!(
        (code, shown.as_str()),
        (
            Some(2),
            "Fatal: CLAUDE_HOST_EXEC or hostExecMode must be on or off.\n"
        )
    );
    assert!(f.tmux.calls().is_empty());
    assert!(!f.tmux_dir().exists());
}

#[test]
fn terminal_session_refuses_a_bad_gpu_setting_before_the_wrap() {
    let mut f = Launch::new();

    f.set("CLAUDE_GPU", Some("yes"));

    let (code, shown, _) = f.run_on_terminal();

    assert_eq!(
        (code, shown.as_str()),
        (Some(2), "Fatal: CLAUDE_GPU must be 0, 1 or unset.\n")
    );
    assert!(f.tmux.calls().is_empty());
}

#[test]
fn terminal_session_sweeps_files_of_dead_launchers() {
    let f = Launch::new();
    let dir = f.tmux_dir();
    let live = process::id();
    let names = [
        "999999999.sock".to_owned(),
        "999999999.args".into(),
        format!("{live}.sock"),
        format!("{live}.args"),
    ];

    DirBuilder::new().mode(0o700).create(&dir).unwrap();

    for name in &names {
        fs::write(dir.join(name), "").unwrap();
    }

    let (_, shown, pid) = f.run_on_terminal();

    assert_eq!(
        names.map(|name| dir.join(name).exists()),
        [false, false, true, true],
        "{shown}"
    );
    assert!(dir.join(format!("{pid}.args")).exists());
}
