use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::process::{Command, Stdio};
use std::{fs, process};

use crate::fixture::{
    CLAUDE_TASK, Fixture, Launcher, TASK, call_log, launch, line, mode, reply, unit,
};

#[test]
fn prompt_lists_every_task_repository() {
    let l = Launcher::spawn(&["projects/app", "projects/lib.rs", "projects/spare"]);
    let (app, lib, spare) = (l.repo("app"), l.repo("lib.rs"), l.repo("spare"));

    l.fx.zenity.set("answer", "1");

    assert_eq!(
        l.exchange(&line(&[(&app, "brief-1.md"), (&spare, "brief-1.md")])),
        reply(&[], &[(&app, "denied"), (&spare, "denied")])
    );
    assert!(l.log.logged(&format!(
        "demo denied reason=\"denied\" repos=\"{app} {spare}\""
    )));
    let text = format!(
        "Meta orchestrator \"demo\" asks to start 2 child sessions.\n\
         Each runs unattended in auto mode with no host-run. Unless the\n\
         SSH agent is off, your key signs commits unasked. A push or login that is\n\
         not approved ahead asks, or is refused under /away.\n\
         \n\
         Each child can read every other repository of the task, untracked\n\
         files included:\n  {app}\n  {lib}\n  {spare}\n\n\
         Look at one with claude-attach demo &lt;slug&gt;."
    );

    assert_eq!(l.fx.zenity.prompts(), [text.as_str()]);
    assert_eq!(
        l.fx.zenity.args(),
        [
            "--list",
            "--checklist",
            "--separator=|",
            "--print-column=2",
            "--timeout=45",
            "--title=Claude meta orchestrator",
            "--width=760",
            &format!("--text={text}"),
            "--column=Start",
            "--column=Repository",
            "--column=New",
            "--column=Brief",
            "TRUE",
            &app,
            "",
            "brief-1.md (preset anthropic)",
            "TRUE",
            &spare,
            "",
            "brief-1.md (preset anthropic)",
        ]
    );
}

#[test]
fn a_launcher_in_a_private_tmux_asks_there_and_starts_children_without_the_marker() {
    for marker in [true, false] {
        let fx = Fixture::new();
        let app = fx.repo("projects/app");
        let mut command = fx.command(process::id(), TASK, std::slice::from_ref(&app));

        command
            .env("XDG_RUNTIME_DIR", &fx.short)
            .env("TMUX", "/run/tmux.sock,4242,0")
            .env("TMUX_PANE", "%7");

        if marker {
            command.env("CLAUDE_JAIL_TMUX", "1");
        }

        // An earlier start's file, which this start rewrites or removes.
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(fx.run.join(TASK))
            .unwrap();
        fs::write(fx.run.join(TASK).join("display"), "/run/old,1,0\n%1\n").unwrap();

        let l = Launcher::run(fx, command, TASK);

        l.jail_appears(&app, "app");
        assert_eq!(
            l.task_launch(&launch(&[(&app, "brief-1.md")])),
            (0, reply(&[&app], &[]), String::new())
        );

        let ask = [
            "list-clients",
            "-t",
            "%7",
            "-f",
            "#{!:#{client_control_mode}}",
            "-F",
            "#{client_activity} #{client_created} #{client_pid} #{session_id} #{client_name}",
        ]
        .map(String::from)
        .to_vec();
        let calls = l.tmux_calls();
        let display = l.fx.run.join(TASK).join("display");
        let (asks, markers) = if marker {
            (2, "1\n1\nunset\n")
        } else {
            (0, "unset\n")
        };
        // The child may outlive a launcher outside tmux and meet one inside it.
        let routing = [
            "-e".into(),
            format!("CLAUDE_PROMPT_DISPLAY={}", display.display()),
            "-e".into(),
            "CLAUDE_PROMPT_ORIGIN=app".into(),
        ];
        let start = calls[asks].iter().position(|arg| arg == "--").unwrap();

        assert_eq!(calls.len(), asks + 1, "{calls:?}");
        assert_eq!(calls[..asks], vec![ask; asks]);
        assert_eq!(calls[asks][4], "new-session");
        assert_eq!(
            calls[asks][start - 4 - routing.len()..start],
            [
                [
                    "-e".into(),
                    "CLAUDE_JAIL_TMUX=1".into(),
                    "-e".into(),
                    format!("CLAUDE_JAIL_DIR={app}"),
                ]
                .as_slice(),
                &routing
            ]
            .concat()
        );
        assert_eq!(fs::read_to_string(l.file("tmux-marker")).unwrap(), markers);

        if marker {
            assert_eq!(
                fs::read_to_string(&display).unwrap(),
                "/run/tmux.sock,4242,0\n%7\n"
            );
            assert_eq!(mode(&display), 0o600);
        } else {
            assert!(!display.exists());
            assert!(!l.file("strip-calls").exists());
            assert!(call_log(&l.file("session-calls")).is_empty());
        }
    }
}

#[test]
fn a_launch_nobody_is_attached_for_is_refused_without_a_dialog() {
    let fx = Fixture::new();
    let app = fx.repo("projects/app");
    let mut command = fx.command(process::id(), TASK, std::slice::from_ref(&app));

    command
        .env("XDG_RUNTIME_DIR", &fx.short)
        .env("TMUX", "/run/tmux.sock,4242,0")
        .env("TMUX_PANE", "%7")
        .env("CLAUDE_JAIL_TMUX", "1");
    fs::write(fx.short.join("no-client"), "").unwrap();

    let l = Launcher::run(fx, command, TASK);

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md")])),
        (
            1,
            reply(
                &[],
                &[(
                    &app,
                    "undecided, no terminal could answer the prompt in time"
                )]
            ),
            String::new()
        )
    );
    assert!(l.fx.zenity.prompts().is_empty());
    assert_eq!(l.used(), None);
    assert!(l.log.logged(&format!(
        "demo denied reason=\"undecided, no terminal could answer the prompt in time\" repos=\"{app}\""
    )));
}

#[test]
fn a_partial_approval_starts_only_the_checked_rows() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));
    let request = launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")]);

    l.jail_appears(&app, "app");
    l.jail_appears(&lib, "lib_rs");
    l.fx.zenity.set("selection", &format!("{app}\n"));

    assert_eq!(
        l.task_launch(&request),
        (1, reply(&[&app], &[(&lib, "deselected")]), String::new())
    );
    assert_eq!(l.tmux_calls().len(), 1);
    assert_eq!(l.used().as_deref(), Some("app/brief-1.md\n"));
    assert_eq!(
        l.fx.zenity.prompts()[1],
        format!(
            "Start 1 child session of meta orchestrator \"demo\"?\n\
             \n  {app}    {} (preset anthropic)",
            l.brief("app", "brief-1.md")
        )
    );
    assert!(l.log.logged(&format!("demo allowed repos=\"{app}\"")));
    assert!(l.log.logged(&format!(
        "demo refused repo=\"{lib}\" reason=\"deselected\""
    )));

    fs::write(l.fx.base.join("selection"), format!("{lib}\n")).unwrap();

    assert_eq!(
        l.task_launch(&launch(&[(&lib, "brief-1.md")])),
        (0, reply(&[&lib], &[]), String::new())
    );
    assert_eq!(
        l.used().as_deref(),
        Some("app/brief-1.md\nlib_rs/brief-1.md\n")
    );
}

#[test]
fn the_prompts_name_the_preset_of_each_child_session() {
    for (inherited, unnamed) in [
        (None, "anthropic"),
        (Some(""), "anthropic"),
        (Some("glm"), "glm"),
    ] {
        let fx = Fixture::new();
        let repos = ["app", "lib.rs", "spare"].map(|repo| fx.repo(&format!("projects/{repo}")));
        let mut command = fx.command(process::id(), TASK, &repos);

        command.envs(inherited.map(|preset| ("CLAUDE_PRESET", preset)));

        let l = Launcher::run(fx, command, TASK);
        let [app, lib, spare] = &repos;

        l.fx.zenity.set(
            "hook",
            &format!(
                "if [[ $checklist ]]; then cp '{}' '{}'; else printf 1 > '{}'; fi\n",
                l.fx.base.join("args").display(),
                l.file("checklist-args").display(),
                l.fx.base.join("answer").display()
            ),
        );

        let request = serde_json::json!({
            "launch": [
                { "repo": app, "brief": "brief-1.md", "preset": "hetzner" },
                { "repo": lib, "brief": "brief-1.md", "preset": "anthropic" },
                { "repo": spare, "brief": "brief-1.md" },
            ]
        });

        assert_eq!(l.task_launch(&request.to_string()).0, 1);

        let args = fs::read_to_string(l.file("checklist-args")).unwrap();
        let args: Vec<&str> = args.split_terminator('\0').collect();
        let unnamed_brief = format!("brief-1.md (preset {unnamed})");

        assert_eq!(
            args[args.len() - 12..],
            [
                "TRUE",
                app,
                "",
                "brief-1.md (preset hetzner)",
                "TRUE",
                lib,
                "",
                "brief-1.md (preset anthropic)",
                "TRUE",
                spare,
                "",
                &unnamed_brief,
            ]
        );
        assert_eq!(
            l.fx.zenity.prompts()[1],
            format!(
                "Start 3 child sessions of meta orchestrator \"demo\"?\n\
                 \n  {app}    {} (preset hetzner)\
                 \n  {lib}    {} (preset anthropic)\
                 \n  {spare}    {} (preset {unnamed})",
                l.brief("app", "brief-1.md"),
                l.brief("lib_rs", "brief-1.md"),
                l.brief("spare", "brief-1.md"),
            )
        );
    }
}

// A terminal 80 wide has no column to spare for these rows.
#[test]
fn the_prompt_names_an_inherited_gpu_in_the_same_rows() {
    for (gpu, access) in [
        (None, "no host-run"),
        (Some("0"), "no host-run"),
        (Some("1"), "the GPU and no host-run"),
    ] {
        let fx = Fixture::new();
        let app = fx.repo("projects/app");
        let mut command = fx.command(process::id(), TASK, std::slice::from_ref(&app));

        command.envs(gpu.map(|gpu| ("CLAUDE_GPU", gpu)));

        let l = Launcher::run(fx, command, TASK);

        l.fx.zenity.set("answer", "1");
        l.exchange(&line(&[(&app, "brief-1.md")]));

        let prompts = l.fx.zenity.prompts();
        let rows: Vec<&str> = prompts[0].lines().skip(1).take(4).collect();

        assert_eq!(
            rows,
            [
                &format!("Each runs unattended in auto mode with {access}. Unless the"),
                "SSH agent is off, your key signs commits unasked. A push or login that is",
                "not approved ahead asks, or is refused under /away.",
                "",
            ]
        );
        assert!(rows.iter().all(|row| row.len() <= 74), "{rows:?}");
    }
}

#[test]
fn deselecting_every_row_starts_nothing() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));

    l.fx.zenity.set("selection", "");

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")])),
        (
            1,
            reply(&[], &[(&app, "deselected"), (&lib, "deselected")]),
            String::new()
        )
    );
    assert_eq!(l.fx.zenity.prompts().len(), 1);
    assert!(l.tmux_calls().is_empty());
    assert_eq!(l.used(), None);
    assert!(!l.fx.run.exists());
    assert!(l.log.logged(&format!(
        "demo refused repo=\"{lib}\" reason=\"deselected\""
    )));
    assert_eq!(
        l.log.lines(),
        [
            format!("demo refused repo=\"{app}\" reason=\"deselected\""),
            format!("demo refused repo=\"{lib}\" reason=\"deselected\""),
        ]
    );
}

#[test]
fn a_jail_in_an_unchecked_repository_does_not_stop_the_checked_one() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));

    l.jail_appears(&app, "app");
    l.fx.zenity.set("selection", &format!("{app}\n"));
    l.fx.zenity.set(
        "hook",
        &format!(
            "printf '%s' '{}' > '{}'\n",
            unit(&lib),
            l.file("units").display()
        ),
    );

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")])),
        (1, reply(&[&app], &[(&lib, "deselected")]), String::new())
    );
    assert_eq!(l.used().as_deref(), Some("app/brief-1.md\n"));
}

#[test]
fn a_denied_question_after_the_checklist_starts_nothing() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));

    l.fx.zenity.set("selection", &format!("{app}\n"));
    l.fx.zenity.set(
        "hook",
        &format!(
            "if [[ ! $checklist ]]; then printf 1 > '{}'; fi\n",
            l.fx.base.join("answer").display()
        ),
    );

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")])),
        (
            1,
            reply(&[], &[(&app, "denied"), (&lib, "deselected")]),
            String::new()
        )
    );
    assert!(
        l.log
            .logged(&format!("demo denied reason=\"denied\" repos=\"{app}\""))
    );
    assert_eq!(l.fx.zenity.prompts().len(), 2);
    assert!(l.tmux_calls().is_empty());
    assert_eq!(l.used(), None);
    assert!(!l.fx.run.exists());
}

#[test]
fn prompt_without_a_terminal_exits_1_silently() {
    let out = Command::new(CLAUDE_TASK)
        .args(["prompt", "/nonexistent/prompt.sock"])
        .stdin(Stdio::null())
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
}
