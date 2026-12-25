use std::collections::BTreeMap;
use std::fs;
use std::fs::DirBuilder;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::time::{Duration, Instant};

use nix::sys::signal::{Signal, kill};
use nix::unistd::{Pid, getuid};
use serde_json::Value;
use test_support::{WAIT, wait_until};

use crate::fixture::{
    CHILD_TMUX_CONF, CLAUDE_TASK, GENERATED, Home, INHERITED_TASK_ENV, NOT_CONFIRMED, TASK,
    answered, assert_meta_argv, task_vars, text,
};

/// The arguments `start` hands `systemd-cat` to run the server.
fn serve_argv(fx: &Home, exe: &str, pid: &str, app: &str, lib: &str) -> Vec<String> {
    [
        "-t",
        "claude-task",
        exe,
        "serve",
        "--zenity",
        &fx.repo("zenity"),
        "--prompt-timeout",
        "45",
        "--tmux",
        &fx.repo("tmux"),
        "--child-tmux-conf",
        CHILD_TMUX_CONF,
        "--systemctl",
        &fx.repo("systemctl"),
        "--claude",
        &fx.repo("claude"),
        "--claude-task",
        exe,
        "--projects-dir",
        &fx.repo("projects"),
        "--task-root",
        &fx.root().display().to_string(),
        "--runtime-dir",
        &fx.run.join("claude-task").display().to_string(),
        "--start-timeout",
        "1",
        "--parent",
        pid,
        TASK,
        app,
        lib,
    ]
    .map(String::from)
    .to_vec()
}

/// The `CLAUDE_` task variables of the meta orchestrator.
fn meta_task_env(task: &str, read_only: &str) -> BTreeMap<String, String> {
    [
        ("CLAUDE_TASK_ROLE", "meta"),
        ("CLAUDE_TASK_DIR", task),
        ("CLAUDE_TASK_SOCK", &format!("{task}.sock")),
        ("CLAUDE_TASK_ADD_DIRS", read_only),
        ("CLAUDE_HANDOFF_DIR", &format!("{task}/handoffs")),
        ("CLAUDE_BIND_RO", read_only),
        ("CLAUDE_BIND_RW", &format!("{task}.sock")),
    ]
    .into_iter()
    .map(|(name, value)| (name.into(), value.into()))
    .collect()
}

#[test]
fn start_runs_the_meta_orchestrator_in_the_task_directory() {
    let fx = Home::new();
    let (app, lib) = (fx.repo("projects/app"), fx.repo("projects/lib.rs"));
    let root = fx.root().display().to_string();
    let task = format!("{root}/{TASK}");
    let start = answered(
        fx.start_command(&[TASK, &app, &lib])
            .envs(INHERITED_TASK_ENV)
            .env_remove("CLAUDE_HOST_EXEC"),
        "y\n",
    );
    let pid = start.id().to_string();
    let output = start.wait_with_output().unwrap();

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!(
            "Task directory: {task}\nRepositories:\n  app  {app}\n  lib_rs  {lib}\n\
             Folder trust will be recorded in {}/.claude.json for:\n  {task}\n  {task}.out\n  \
             {task}.out/app\n  {task}.out/lib_rs\nStart the meta orchestrator? [y/N] ",
            fx.home.display()
        )
    );
    assert_eq!(text(&output.stderr), "");

    for dir in [
        "",
        "/demo",
        "/demo.state",
        "/demo.out",
        "/demo.out/app",
        "/demo.out/lib_rs",
    ] {
        let meta = fs::symlink_metadata(format!("{root}{dir}")).unwrap();

        assert!(meta.is_dir(), "{dir}");
        assert_eq!(meta.mode() & 0o7777, 0o700, "{dir}");
        assert_eq!(meta.uid(), getuid().as_raw(), "{dir}");
    }

    for dir in [&task, &format!("{task}.out/app")] {
        assert_eq!(fs::read_dir(dir).unwrap().count(), 0, "{dir}");
    }

    let exe = fs::canonicalize(CLAUDE_TASK).unwrap().display().to_string();

    assert_eq!(fx.list("cat-argv"), serve_argv(&fx, &exe, &pid, &app, &lib));
    assert_meta_argv(&fx, TASK, &[]);
    assert_eq!(fx.read("claude-cwd"), format!("{task}\n"));
    assert_eq!(fx.read("claude-sock"), "yes\n");

    let env = fx.claude_env();
    let read_only = format!("{app}:{lib}:{task}.out");
    assert_eq!(task_vars(&env), meta_task_env(&task, &read_only));
    assert!(!env.contains_key("CLAUDE_HOST_EXEC"), "{env:?}");
    assert_eq!(env["PWD"], task);
    assert!(
        env["PATH"].starts_with(&format!("{}:", fx.repo("bin"))),
        "{}",
        env["PATH"]
    );

    let serve_env = fx.list("cat-env");
    let has = |prefix: &str| serve_env.iter().any(|entry| entry.starts_with(prefix));

    for prefix in ["CLAUDE_TASK_", "CLAUDE_BIND_", "CLAUDE_HANDOFF_"] {
        assert!(!has(prefix), "{prefix}");
    }
    assert!(!has(&format!("PATH={}:", fx.repo("bin"))), "{serve_env:?}");
}

#[test]
fn start_hands_on_a_library_path_only_as_a_copy() {
    let fx = Home::new();
    let mut command = fx.start_command(&[TASK, &fx.repo("projects/app")]);

    command
        .env("LD_LIBRARY_PATH", "/none")
        .env("CLAUDE_JAIL_PASS_LD_LIBRARY_PATH", "/older");

    let output = answered(&mut command, "y\n").wait_with_output().unwrap();
    let env = fx.claude_env();

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(fx.file("cat-argv").exists());
    assert!(!fx.file("ld.log").exists());
    assert!(!env.contains_key("LD_LIBRARY_PATH"), "{env:?}");
    assert_eq!(env["CLAUDE_JAIL_PASS_LD_LIBRARY_PATH"], "/none");
}

#[test]
fn start_without_repositories_starts_a_discovery_task() {
    let fx = Home::new();
    let (app, stray) = (fx.repo("projects/app"), fx.repo("outside/stray"));
    let projects = fx.repo("projects");
    let task = format!("{}/{TASK}", fx.root().display());
    let disclosure = format!(
        "Discovery task: the meta orchestrator can read everything under {projects}, untracked \
         files included, and has internet access. It proposes the repositories; every launch \
         asks on the host first.\n"
    );
    let output = fx.start(&[TASK], "y\n");

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        format!(
            "Task directory: {task}\nRepositories: none chosen yet\n{disclosure}\
             Folder trust will be recorded in {}/.claude.json for:\n  {task}\n  {task}.out\n\
             Start the meta orchestrator? [y/N] ",
            fx.home.display()
        )
    );
    assert_eq!(fx.list("cat-argv").last().map(String::as_str), Some(TASK));

    let out = format!("{task}.out");
    let expected: BTreeMap<String, String> = [
        ("CLAUDE_TASK_ROLE", "meta"),
        ("CLAUDE_TASK_DIR", &task),
        ("CLAUDE_TASK_SOCK", &format!("{task}.sock")),
        ("CLAUDE_TASK_ADD_DIRS", &out),
        ("CLAUDE_TASK_PROJECTS", &projects),
        ("CLAUDE_HANDOFF_DIR", &format!("{task}/handoffs")),
        ("CLAUDE_BIND_RO", &out),
        ("CLAUDE_BIND_RW", &format!("{task}.sock")),
    ]
    .into_iter()
    .map(|(name, value)| (name.into(), value.into()))
    .collect();

    assert_eq!(task_vars(&fx.claude_env()), expected);

    let members = format!("{task}.state/repos");

    // A blank line and a repeated path, as hand edits and a retried record leave them.
    fs::write(&members, format!("{app}\n\n{app}\n")).unwrap();

    let output = fx.start(&[TASK], "n\n");

    assert_eq!(text(&output.stderr), NOT_CONFIRMED);
    assert_eq!(
        text(&output.stdout),
        format!(
            "Task directory: {task}\nRepositories:\n  app  {app}\n{disclosure}\
             Start the meta orchestrator? [y/N] "
        )
    );

    let output = fx.start(&[TASK], "y\n");

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(Path::new(&format!("{out}/app")).is_dir());

    fs::write(&members, format!("{app}\n{stray}\n")).unwrap();

    let output = fx.start(&[TASK], "y\n");

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"");
    assert_eq!(
        text(&output.stderr),
        format!(
            "claude-task: repository \"{stray}\" in {members}: outside the projects directory\n"
        )
    );
}

#[test]
fn start_passes_the_callers_host_broker_setting_to_the_meta_orchestrator() {
    for mode in ["on", "off"] {
        let fx = Home::new();
        let output = answered(
            fx.start_command(&[TASK, &fx.repo("projects/app")])
                .env("CLAUDE_HOST_EXEC", mode),
            "y\n",
        )
        .wait_with_output()
        .unwrap();

        assert!(output.status.success(), "{}", text(&output.stderr));
        assert_eq!(fx.claude_env()["CLAUDE_HOST_EXEC"], mode);
    }
}

#[test]
fn start_with_a_handoff_passes_it_as_the_first_prompt() {
    let fx = Home::new();
    let plan = fx.handoffs().join("plan-1.md").display().to_string();

    fs::write(&plan, "# plan\n").unwrap();

    let output = fx.start(&[TASK, &fx.repo("projects/app"), "--from", &plan], "y\n");

    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_meta_argv(
        &fx,
        TASK,
        &[format!(
            "Read the handoff at {plan} and plan the cross-repository task it describes."
        )],
    );
    assert_eq!(fx.claude_env()["CLAUDE_HANDOFF_FILE"], plan);
}

#[test]
fn start_refuses_a_handoff_outside_the_handoff_directory_or_through_a_symlink() {
    let fx = Home::new();
    let meta = fx.handoffs();

    fs::write(meta.join("plan.md"), "# plan\n").unwrap();
    fs::write(meta.join("Plan.md"), "# plan\n").unwrap();
    fs::write(fx.home.join(".claude/handoffs/plan.md"), "# plan\n").unwrap();
    symlink("plan.md", meta.join("link.md")).unwrap();

    for from in [
        meta.join("link.md"),
        fx.home.join(".claude/handoffs/plan.md"),
        meta.join("Plan.md"),
        meta.join("missing.md"),
        meta.clone(),
    ] {
        let output = fx.start(
            &[
                TASK,
                &fx.repo("projects/app"),
                "--from",
                &from.to_string_lossy(),
            ],
            "y\n",
        );

        assert_eq!(output.status.code(), Some(1), "{from:?}");
        assert_eq!(output.stdout, b"", "{from:?}");
        assert_eq!(
            text(&output.stderr),
            format!(
                "claude-task: --from {}: not a regular file named [a-z0-9-]+.md in {}\n",
                from.display(),
                meta.display()
            )
        );
    }
    assert!(!fx.home.join(".local").exists());
    assert!(!fx.file("cat-argv").exists());
}

#[test]
fn start_refuses_a_handoff_directory_that_is_a_symlink() {
    let fx = Home::new();
    let meta = fx.handoffs();
    let elsewhere = fx.home.join("elsewhere");

    fs::remove_dir(&meta).unwrap();
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("plan.md"), "# plan\n").unwrap();
    symlink(&elsewhere, &meta).unwrap();

    let from = meta.join("plan.md");
    let output = fx.start(
        &[
            TASK,
            &fx.repo("projects/app"),
            "--from",
            &from.to_string_lossy(),
        ],
        "y\n",
    );

    assert_eq!(output.status.code(), Some(1));
    assert!(
        text(&output.stderr).contains("not a regular file named"),
        "{}",
        text(&output.stderr)
    );
    assert!(!fx.home.join(".local").exists());
    assert!(!fx.file("cat-argv").exists());
}

#[test]
fn start_refuses_bad_names_and_repositories() {
    let fx = Home::new();
    let (app, inner, stray, other) = (
        fx.repo("projects/app"),
        fx.repo("projects/app/inner"),
        fx.repo("outside/stray"),
        fx.repo("outside/app"),
    );
    let path = |arg: &str| {
        format!(
            "\"{arg}\" is a path, not a task name; name the task first, as in claude-meta \
             <task> <repo>..., or run claude-meta alone for a discovery task"
        )
    };

    for (args, message) in [
        (vec!["Bad", &app], "invalid task name \"Bad\"".to_owned()),
        (vec![&app, &inner], path(&app)),
        (vec!["."], path(".")),
        (vec!["..", &app], path("..")),
        (
            vec![TASK, &stray],
            format!("repository \"{stray}\": outside the projects directory"),
        ),
        (
            vec![TASK, &app, &inner],
            format!("the repositories \"{app}\" and \"{inner}\" are nested"),
        ),
        (
            vec![TASK, &app, &other],
            "two repositories share the slug app".into(),
        ),
    ] {
        let output = fx.start(&args, "y\n");

        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(output.stdout, b"", "{args:?}");
        assert_eq!(text(&output.stderr), format!("claude-task: {message}\n"));
    }
    assert!(!fx.home.join(".local").exists());
    assert!(!fx.file("cat-argv").exists());
}

#[test]
fn a_refusal_at_the_confirmation_creates_and_starts_nothing() {
    let fx = Home::new();
    let claude_json = fx.home.join(".claude.json");
    let before = fs::read(&claude_json).unwrap();

    for answer in ["n\n", "", "\n", "yes please\n", "Yes\n"] {
        let output = fx.start(&[TASK, &fx.repo("projects/app")], answer);

        assert_eq!(output.status.code(), Some(1), "{answer:?}");
        assert_eq!(text(&output.stderr), NOT_CONFIRMED, "{answer:?}");
        assert_eq!(fs::read(&claude_json).unwrap(), before, "{answer:?}");
    }
    assert!(!fx.home.join(".local").exists());
    assert!(!fx.file("cat-argv").exists());
    assert!(!fx.claude_ran());
}

#[test]
fn a_second_start_for_a_live_task_is_refused() {
    let fx = Home::new();
    let app = fx.repo("projects/app");

    fs::write(fx.file("claude-hold"), "").unwrap();

    let first = answered(&mut fx.start_command(&[TASK, &app]), "y\n");

    assert!(wait_until(|| fx.file("claude-entered").exists(), WAIT));

    let second = fx.start(&[TASK, &app], "y\n");

    assert_eq!(second.status.code(), Some(1));
    assert_eq!(
        text(&second.stderr),
        "claude-task: another launcher serves task demo; claude-attach attaches to a running \
         session\n"
    );

    fs::write(fx.file("claude-release"), "").unwrap();
    assert!(first.wait_with_output().unwrap().status.success());
}

#[test]
fn a_second_start_for_a_live_named_task_shows_its_name_and_id() {
    let fx = Home::new();

    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(fx.root().join(GENERATED))
        .unwrap();
    symlink(GENERATED, fx.root().join("alpha")).unwrap();
    fs::write(fx.file("claude-hold"), "").unwrap();

    let first = answered(&mut fx.start_command(&["alpha"]), "y\n");

    assert!(wait_until(|| fx.file("claude-entered").exists(), WAIT));

    let second = fx.start(&["alpha"], "y\n");

    assert_eq!(second.status.code(), Some(1));
    assert_eq!(
        text(&second.stderr),
        format!(
            "claude-task: another launcher serves task alpha ({GENERATED}); claude-attach \
             attaches to a running session\n"
        )
    );

    fs::write(fx.file("claude-release"), "").unwrap();
    assert!(first.wait_with_output().unwrap().status.success());
}

#[test]
fn a_launcher_that_exits_stops_the_start() {
    let fx = Home::new();

    fs::write(fx.file("cat-fail"), "").unwrap();

    let started = Instant::now();
    let output = fx.start(&[TASK, &fx.repo("projects/app")], "y\n");

    // The launcher's timeout ends the start with the same message.
    assert!(started.elapsed() < Duration::from_secs(WAIT));
    assert_eq!(output.status.code(), Some(1));
    assert!(
        text(&output.stderr).ends_with(
            "claude-task: the launcher did not start; see journalctl --user -t claude-task\n"
        ),
        "{}",
        text(&output.stderr)
    );
    assert!(!fx.claude_ran());
}

#[test]
fn a_foreign_socket_owner_does_not_count_as_the_launcher() {
    let fx = Home::new();
    let sock = fx.root().join(format!("{TASK}.sock"));

    fs::create_dir_all(fx.root()).unwrap();
    fs::set_permissions(fx.root(), fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(fx.file("cat-sleep"), "").unwrap();

    // The launcher never comes up here, so the default timeout runs out.
    let mut config: Value = serde_json::from_str(&fx.read("config.json")).unwrap();

    config.as_object_mut().unwrap().remove("launcherTimeout");
    fs::write(fx.file("config.json"), config.to_string()).unwrap();

    let _foreign = UnixListener::bind(&sock).unwrap();
    let started = Instant::now();
    let output = fx.start(&[TASK, &fx.repo("projects/app")], "y\n");

    if let Ok(pid) = fs::read_to_string(fx.file("cat-pid")) {
        let _ = kill(Pid::from_raw(pid.parse().unwrap()), Signal::SIGKILL);
    }

    assert!(started.elapsed() >= Duration::from_secs(5));
    assert_eq!(output.status.code(), Some(1));
    assert!(
        text(&output.stderr).ends_with(
            "claude-task: the launcher did not start; see journalctl --user -t claude-task\n"
        ),
        "{}",
        text(&output.stderr)
    );
    assert!(!fx.claude_ran());
}

#[test]
fn a_rerun_over_directories_a_jail_changed_works() {
    let fx = Home::new();
    let app = fx.repo("projects/app");
    let task = fx.root().join(TASK);

    assert!(fx.start(&[TASK, &app], "y\n").status.success());
    fs::remove_file(fx.file("claude-sock")).unwrap();

    for dir in [task.clone(), fx.root().join("demo.out/app")] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let output = fx.start(&[TASK, &app], "y\n");

    assert!(output.status.success(), "{}", text(&output.stderr));

    let out = fx.root().join("demo.out/app");

    fs::remove_file(fx.file("claude-sock")).unwrap();
    fs::remove_dir(&out).unwrap();
    fs::create_dir(fx.root().join("elsewhere")).unwrap();
    symlink("../elsewhere", &out).unwrap();

    fs::remove_file(fx.file("claude-argv")).unwrap();
    let output = fx.start(&[TASK, &app], "y\n");

    assert_eq!(output.status.code(), Some(1));
    assert!(
        text(&output.stderr).starts_with(&format!("claude-task: {}: ", out.display())),
        "{}",
        text(&output.stderr)
    );
    assert!(!fx.claude_ran());
}

#[test]
fn an_unusable_existing_directory_is_refused() {
    for (name, prepare) in [
        ("demo.out", "mode"),
        ("demo.state", "mode"),
        ("demo.out", "symlink"),
        ("demo.state", "file"),
    ] {
        let fx = Home::new();
        let root = fx.root();

        fs::create_dir_all(root.join("elsewhere")).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(root.join("elsewhere"), fs::Permissions::from_mode(0o700)).unwrap();

        match prepare {
            "mode" => {
                fs::create_dir(root.join(name)).unwrap();
                fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o755)).unwrap();
            }
            "symlink" => symlink("elsewhere", root.join(name)).unwrap(),
            _ => fs::write(root.join(name), "").unwrap(),
        }

        let output = fx.start(&[TASK, &fx.repo("projects/app")], "y\n");

        assert_eq!(output.status.code(), Some(1), "{name}");
        assert!(
            text(&output.stderr)
                .starts_with(&format!("claude-task: {}: ", root.join(name).display())),
            "{name}: {}",
            text(&output.stderr)
        );
        assert!(!fx.file("cat-argv").exists());
    }
}
