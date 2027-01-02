use std::os::unix::fs::symlink;
use std::process::Command;
use std::{fs, process, thread};

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde_json::Value;
use test_support::{Log, Served};

use crate::fixture::{
    Fixture, INHERITED_SETTINGS, Launcher, TASK, TASK_LAUNCH, accepts, launch, launch_record, line,
    mode, new_session, reply, unit, wait_child,
};

#[test]
fn a_child_fetches_in_the_mode_its_launcher_inherited() {
    let settings = ["confirm", "prompt", "local", "1", "1", "hetzner"];
    let fx = Fixture::new();
    let mut command = fx.command(process::id(), TASK, &[fx.repo("projects/app")]);

    command.envs(INHERITED_SETTINGS.into_iter().zip(settings));

    let l = Launcher::run(fx, command, TASK);
    let app = l.repo("app");

    l.jail_appears(&app, "app");

    // The request comes from the jail, so its own values must not count.
    let output = Command::new(TASK_LAUNCH)
        .arg(launch(&[(&app, "brief-1.md")]))
        .env("CLAUDE_TASK_SOCK", &l.sock)
        .envs(
            INHERITED_SETTINGS
                .into_iter()
                .zip(["auto", "relay", "", "0", "0", "glm"]),
        )
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");

    let record: Value =
        serde_json::from_slice(&fs::read(l.fx.run.join(TASK).join("app.json")).unwrap()).unwrap();

    assert_eq!(
        INHERITED_SETTINGS.map(|name| record["environment"][name].clone()),
        settings
    );
}

#[test]
fn no_library_path_reaches_what_the_launcher_starts() {
    let fx = Fixture::new();
    let mut command = fx.command(process::id(), TASK, &[fx.repo("projects/app")]);

    command.env("LD_LIBRARY_PATH", "/none");

    let l = Launcher::run(fx, command, TASK);
    let app = l.repo("app");

    l.jail_appears(&app, "app");

    let (code, _, stderr) = l.task_launch(&launch(&[(&app, "brief-1.md")]));

    assert_eq!(code, 0, "{stderr}");
    assert!(!l.tmux_calls().is_empty());
    assert!(l.file("systemctl-argv").exists());
    assert!(!l.file("ld.log").exists());
}

/// The checklist and the confirmation that ask to start `app` and `lib`.
fn two_child_prompts(l: &Launcher, app: &str, lib: &str, brief: &str) -> [String; 2] {
    [
        format!(
            "Meta orchestrator \"demo\" asks to start 2 child sessions.\n\
             Each runs unattended in auto mode with no host-run. Unless the\n\
             SSH agent is off, your key signs commits unasked. A push or login that is\n\
             not approved ahead asks, or is refused under /away.\n\
             \n\
             Each child can read every other repository of the task, untracked\n\
             files included:\n  {app}\n  {lib}\n\n\
             Look at one with claude-attach demo &lt;slug&gt;."
        ),
        format!(
            "Start 2 child sessions of meta orchestrator \"demo\"?\n\
             \n  {app}    {brief} (preset anthropic)\n  {lib}    {} (preset anthropic)",
            l.brief("lib_rs", "brief-1.md")
        ),
    ]
}

#[test]
fn valid_launch_starts_two_children() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));

    l.jail_appears(&app, "app");
    l.jail_appears(&lib, "lib_rs");

    let request = launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")]);

    assert_eq!(
        l.task_launch(&request),
        (0, reply(&[&app, &lib], &[]), String::new())
    );
    assert_eq!(l.members(), None);

    let run = l.fx.run.join(TASK);
    assert_eq!(
        l.tmux_calls(),
        [
            new_session(&run, "app", &app),
            new_session(&run, "lib_rs", &lib)
        ]
    );
    assert_eq!(
        ["cwd.app", "cwd.lib_rs"].map(|name| fs::read_to_string(l.file(name)).unwrap()),
        [&app, &lib].map(|repo| format!("{repo}\n"))
    );
    assert_eq!(mode(&run), 0o700);
    assert_eq!(mode(run.join("app.json")), 0o600);

    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(run.join("app.json")).unwrap()).unwrap();
    let brief = l.brief("app", "brief-1.md");

    assert_eq!(record, launch_record(&l, None, &l.out("app"), &brief));

    assert_eq!(
        l.fx.zenity.prompts(),
        two_child_prompts(&l, &app, &lib, &brief)
    );
    assert_eq!(
        l.fx.zenity.args(),
        [
            "--question",
            "--no-markup",
            "--default-cancel",
            "--timeout=45",
            "--title=Claude meta orchestrator",
            "--width=760",
            &format!("--text={}", l.fx.zenity.prompts()[1]),
        ]
    );
    assert_eq!(
        l.used().as_deref(),
        Some("app/brief-1.md\nlib_rs/brief-1.md\n")
    );
    assert_eq!(
        fs::read_to_string(l.file("systemctl-argv")).unwrap(),
        "--user\0show\0claude-jail-*.service\0claude-job-*.service\0-p\0Id\0-p\0BindPaths\0"
    );
    assert!(l.log.logged(&format!("demo allowed repos=\"{app} {lib}\"")));
    assert!(l.log.logged(&format!("demo started repo=\"{lib}\"")));
}

#[test]
fn a_child_starts_without_the_view_of_the_previous_one() {
    let l = Launcher::start();
    let app = l.repo("app");
    let view = l.status_file("app").with_file_name("view");

    l.jail_appears(&app, "app");
    fs::write(&view, "main").unwrap();
    // The fake tmux sources this at `new-session`, whose third argument is `-f`.
    fs::write(
        l.file("on.-f"),
        format!("printf agent >> '{}'\n", view.display()),
    )
    .unwrap();

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md")])),
        (0, reply(&[&app], &[]), String::new())
    );
    assert_eq!(fs::read_to_string(&view).unwrap(), "agent");
}

#[test]
fn denied_prompt_starts_nothing_and_spends_no_brief() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));

    l.fx.zenity.set("answer", "1");

    let request = launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")]);

    assert_eq!(
        l.task_launch(&request),
        (
            1,
            reply(&[], &[(&app, "denied"), (&lib, "denied")]),
            String::new()
        )
    );
    assert_eq!(l.fx.zenity.prompts().len(), 1);
    assert!(l.tmux_calls().is_empty());
    assert_eq!(l.used(), None);
    assert!(!l.fx.run.exists());
}

#[test]
fn repository_outside_the_named_set_is_refused_without_a_prompt() {
    let fx = Fixture::new();

    // A named set ignores the members a discovery run of the task recorded.
    fs::write(
        fx.root.join(format!("{TASK}.state/repos")),
        format!("{}\n", fx.repo("projects/spare")),
    )
    .unwrap();

    let l = Launcher::serve(fx, &["projects/app", "projects/lib.rs"]);
    let (app, spare) = (l.repo("app"), l.repo("spare"));

    assert_eq!(
        l.exchange(&line(&[(&spare, "brief-1.md")])),
        reply(&[], &[(&spare, "not in the task")])
    );
    assert_eq!(
        l.exchange(&line(&[
            (&app, "brief-1.md"),
            ("/nonexistent", "brief-1.md")
        ])),
        reply(
            &[],
            &[
                (&app, "another repository was refused"),
                ("/nonexistent", "not in the task")
            ]
        )
    );
    assert!(l.fx.zenity.prompts().is_empty());
    assert!(l.tmux_calls().is_empty());
    assert!(!l.file("systemctl-argv").exists());
}

#[test]
fn repository_outside_the_projects_directory_is_refused() {
    let l = Launcher::spawn(&["projects/app", "outside/stray"]);
    let stray = l.fx.repo("outside/stray");

    assert_eq!(
        l.exchange(&line(&[(&stray, "brief-1.md")])),
        reply(&[], &[(&stray, "outside the projects directory")])
    );
    assert!(l.fx.zenity.prompts().is_empty());
}

#[test]
fn a_used_brief_is_refused() {
    let mut l = Launcher::start();
    let app = l.repo("app");
    let request = launch(&[(&app, "brief-1.md")]);

    l.jail_appears(&app, "app");
    assert_eq!(l.task_launch(&request).0, 0);
    // The child has ended, so only the used brief stands in the way.
    fs::remove_file(l.file("units")).unwrap();

    assert_eq!(
        l.task_launch(&request),
        (
            1,
            reply(&[], &[(&app, "brief already used")]),
            String::new()
        )
    );
    assert_eq!(l.fx.zenity.prompts().len(), 2);
    assert_eq!(l.tmux_calls().len(), 1);

    kill(Pid::from_raw(l.server.child.id() as i32), Signal::SIGTERM).unwrap();
    assert!(wait_child(&mut l.server.child).success());

    let mut restarted =
        l.fx.command(process::id(), TASK, &[app.clone(), l.repo("lib.rs")])
            .spawn()
            .unwrap();
    let _log = Log::capture(&mut restarted);
    let _restarted = Served::new(restarted, [l.fx.base.clone(), l.fx.short.clone()]);

    assert!(accepts(&l.sock), "the launcher did not restart");
    assert_eq!(
        l.task_launch(&request),
        (
            1,
            reply(&[], &[(&app, "brief already used")]),
            String::new()
        )
    );
}

#[test]
fn symlinked_or_missing_briefs_are_refused() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));
    let repos = l.fx.root.join(TASK).join("repos");

    symlink("brief-1.md", repos.join("app/brief-2.md")).unwrap();
    fs::rename(repos.join("lib_rs"), repos.join("elsewhere")).unwrap();
    symlink("elsewhere", repos.join("lib_rs")).unwrap();

    for (repo, brief, reason) in [
        (&app, "brief-2.md", "brief not found"),
        (&lib, "brief-1.md", "brief not found"),
        (&app, "brief-3.md", "brief not found"),
        (&app, "../app/brief-1.md", "invalid brief name"),
    ] {
        assert_eq!(
            l.exchange(&line(&[(repo, brief)])),
            reply(&[], &[(repo, reason)]),
            "{brief}"
        );
    }
    assert!(l.fx.zenity.prompts().is_empty());
}

#[test]
fn a_live_jail_in_the_repository_is_refused() {
    let l = Launcher::start();
    let app = l.repo("app");
    let request = line(&[(&app, "brief-1.md")]);

    fs::write(l.file("units"), unit(&app)).unwrap();
    assert_eq!(
        l.exchange(&request),
        reply(&[], &[(&app, "a jail runs in the repository")])
    );

    fs::write(l.file("systemctl-fail"), "").unwrap();
    assert_eq!(
        l.exchange(&request),
        reply(&[], &[(&app, "systemctl failed")])
    );
    assert!(l.fx.zenity.prompts().is_empty());
}

#[test]
fn oversized_and_malformed_requests_are_refused() {
    let l = Launcher::start();
    let app = l.repo("app");
    let long = format!(
        "{{\"launch\":[{{\"repo\":\"{}\",\"brief\":\"b.md\"}}]}}\n",
        "a".repeat(5000)
    );

    assert_eq!(
        l.exchange(long.as_bytes()),
        reply(&[], &[("", "request too long")])
    );

    for line in [
        format!("{{\"launch\":[{{\"repo\":\"{app}\",\"brief\":\"brief-1.md\"}}],\"extra\":1}}\n"),
        format!("{{\"launch\":[{{\"repo\":\"{app}\",\"brief\":\"brief-1.md\",\"cwd\":\"/\"}}]}}\n"),
        format!("[{{\"launch\":[{{\"repo\":\"{app}\",\"brief\":\"brief-1.md\"}}]}}]\n"),
        "{\"launch\":[{\"repo\":\"/a\u{1b}\",\"brief\":\"b.md\"}]}\n".into(),
    ] {
        assert_eq!(
            l.exchange(line.as_bytes()),
            reply(&[], &[("", "malformed request")]),
            "{line}"
        );
    }

    assert_eq!(
        l.exchange(b"{\"launch\":[]}\n"),
        reply(&[], &[("", "empty request")])
    );
    assert_eq!(
        l.exchange(&line(&[(&app, "brief-1.md"), (&app, "brief-2.md")])),
        reply(
            &[],
            &[
                (&app, "another repository was refused"),
                (&app, "named twice")
            ]
        )
    );
    assert!(l.fx.zenity.prompts().is_empty());
    assert!(
        l.log
            .logged("demo invalid reason=\"empty request\" request=\"{\\\"launch\\\":[]}\\n\"")
    );
}

#[test]
fn second_request_during_a_launch_is_refused() {
    let l = Launcher::start();
    let app = l.repo("app");
    let request = line(&[(&app, "brief-1.md")]);

    l.fx.zenity.hold_prompt();
    l.fx.zenity.set("answer", "1");

    thread::scope(|s| {
        let first = s.spawn(|| l.exchange(&request));

        assert!(l.fx.zenity.entered());
        assert_eq!(l.exchange(&request), reply(&[], &[("", "busy")]));
        l.fx.zenity.set("release", "");
        assert_eq!(first.join().unwrap(), reply(&[], &[(&app, "denied")]));
    });
}

#[test]
fn a_second_launcher_for_a_live_task_exits() {
    let l = Launcher::start();
    let mut second =
        l.fx.command(process::id(), TASK, &[l.repo("app")])
            .spawn()
            .unwrap();
    let status = wait_child(&mut second);
    let mut stderr = String::new();

    std::io::Read::read_to_string(&mut second.stderr.take().unwrap(), &mut stderr).unwrap();

    assert_eq!(status.code(), Some(1));
    assert_eq!(
        stderr,
        "claude-task: another launcher serves task demo; claude-attach attaches to a running \
         session\n"
    );
    assert_eq!(
        l.exchange(b"{\"launch\":[]}\n"),
        reply(&[], &[("", "empty request")])
    );
}

#[test]
fn no_jail_unit_within_the_start_timeout() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));

    l.jail_appears(&lib, "lib_rs");
    fs::write(l.file("tmux-fail.lib_rs"), "").unwrap();

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")])),
        (
            1,
            reply(
                &[],
                &[(&lib, "tmux failed"), (&app, "no jail unit appeared")]
            ),
            String::new()
        )
    );
    assert_eq!(l.tmux_calls().len(), 2);
    assert_eq!(
        l.used().as_deref(),
        Some("app/brief-1.md\nlib_rs/brief-1.md\n")
    );
}

#[test]
fn a_failed_tmux_does_not_stop_the_others() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));

    l.jail_appears(&lib, "lib_rs");
    fs::write(l.file("tmux-fail.app"), "").unwrap();

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")]))
            .1,
        reply(&[&lib], &[(&app, "tmux failed")])
    );
}

#[test]
fn startup_refuses_bad_names() {
    let fx = Fixture::new();

    for (task, repos, message) in [
        (
            "Bad",
            vec![fx.repo("projects/app")],
            "invalid task name \"Bad\"",
        ),
        (
            TASK,
            vec!["/x/a.b".into(), "/y/a_b".into()],
            "two repositories share the slug a_b",
        ),
        (
            TASK,
            vec!["relative".into()],
            "invalid repository \"relative\"",
        ),
        (
            TASK,
            vec!["/x/a".into(), "/x/a/b".into()],
            "the repositories \"/x/a\" and \"/x/a/b\" are nested",
        ),
    ] {
        let output = fx.command(process::id(), task, &repos).output().unwrap();

        assert_eq!(output.status.code(), Some(1), "{task} {repos:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            format!("claude-task: {message}\n")
        );
    }
    assert!(!fx.root.join(format!("{TASK}.sock")).exists());

    for dir in [&fx.base, &fx.short] {
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn serve_exits_unless_the_named_parent_is_its_parent() {
    let fx = Fixture::new();
    let output = fx
        .command(1, TASK, &[fx.repo("projects/app")])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "claude-task: the parent is not process 1\n"
    );
    assert!(!fx.root.join(format!("{TASK}.sock")).exists());

    for dir in [&fx.base, &fx.short] {
        fs::remove_dir_all(dir).unwrap();
    }
}
