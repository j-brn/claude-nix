//! Launch entries that name a line of a repository, and the sessions they start.

use std::fs::File;
use std::{fs, process};

use nix::fcntl::{Flock, FlockArg};
use serde_json::{Value, json};
use test_support::{WAIT, wait_until};

use crate::fixture::{
    Fixture, Launcher, TASK, call_log, discovery_with_claude_json, launch, launch_lines,
    launch_record, line, mode, new_session, no_status, reply, trusted,
};

/// Saves the arguments of the checklist call, which the question after it overwrites.
fn keep_checklist_args(l: &Launcher) {
    l.fx.zenity.set(
        "hook",
        &format!(
            "if [[ $checklist ]]; then cp '{}' '{}'; fi\n",
            l.fx.base.join("args").display(),
            l.file("checklist-args").display()
        ),
    );
}

#[test]
fn two_sessions_of_one_repository_start_with_their_own_paths() {
    let l = Launcher::start();
    let app = l.repo("app");
    let session = format!("{app}+api");
    let run = l.fx.run.join(TASK);
    let root = l.fx.root.display().to_string();
    let out = l.out("app+api");
    let brief = l.add_brief("app+api", "brief-1.md");

    fs::create_dir_all(l.fx.base.join("home")).unwrap();
    fs::write(l.fx.base.join("home/.claude.json"), r#"{"projects":{}}"#).unwrap();
    keep_checklist_args(&l);
    l.jail_appears(&app, "app");
    l.jail_appears(&app, "app+api");

    assert_eq!(
        l.task_launch(&launch_lines(&[
            (&app, "brief-1.md", None),
            (&app, "brief-1.md", Some("api"))
        ])),
        (0, reply(&[&app, &session], &[]), String::new())
    );
    assert_eq!(
        l.tmux_calls(),
        ["app", "app+api"].map(|session| new_session(&run, session, &app))
    );
    assert_eq!(
        l.used().as_deref(),
        Some("app/brief-1.md\napp+api/brief-1.md\n")
    );
    assert_eq!(l.members(), None);
    assert_eq!(mode(run.join("app+api.json")), 0o600);

    let record: Value =
        serde_json::from_slice(&fs::read(run.join("app+api.json")).unwrap()).unwrap();

    assert_eq!(record, launch_record(&l, Some("api"), &out, &brief));
    assert_eq!(brief, format!("{root}/demo/repos/app+api/brief-1.md"));

    // The line session's out directory is made and trusted after the prompt; the
    // repository was trusted when the task started.
    assert_eq!(mode(&out), 0o700);
    assert!(trusted(&l, &out));
    assert!(!trusted(&l, &app));

    let args = fs::read_to_string(l.file("checklist-args")).unwrap();
    let args: Vec<&str> = args.split_terminator('\0').collect();
    let prompts = l.fx.zenity.prompts();

    assert_eq!(
        args[args.len() - 8..],
        [
            "TRUE",
            &app,
            "",
            "brief-1.md (preset anthropic)",
            "TRUE",
            &session,
            "",
            "brief-1.md (preset anthropic)"
        ]
    );
    assert!(
        prompts[0].contains(
            "\nSessions of one repository share its checkout and git data, so each\n\
             can change the work of the others.\n"
        ),
        "{}",
        prompts[0]
    );
    assert!(
        prompts[1].ends_with(&format!(
            "\n  {app}    {} (preset anthropic)\n  {session}    {brief} (preset anthropic)",
            l.brief("app", "brief-1.md")
        )),
        "{}",
        prompts[1]
    );
    assert!(
        l.log
            .logged(&format!("demo allowed repos=\"{app} {session}\""))
    );
    assert!(l.log.logged(&format!("demo started repo=\"{session}\"")));
    assert_eq!(
        l.status()
            .iter()
            .map(|row| row["slug"].clone())
            .collect::<Vec<_>>(),
        ["app", "app+api", "lib_rs"]
    );
}

#[test]
fn a_launch_record_holds_the_preset_of_its_entry() {
    let l = Launcher::start();
    let app = l.repo("app");
    let session = format!("{app}+api");
    let run = l.fx.run.join(TASK);

    l.add_brief("app", "brief-1.md");
    l.add_brief("app+api", "brief-1.md");
    keep_checklist_args(&l);
    l.jail_appears(&app, "app");
    l.jail_appears(&app, "app+api");

    assert_eq!(
        l.task_launch(
            &serde_json::json!({
                "launch": [
                    { "repo": app, "brief": "brief-1.md" },
                    { "repo": app, "brief": "brief-1.md", "line": "api", "preset": "hetzner" },
                ]
            })
            .to_string()
        ),
        (0, reply(&[&app, &session], &[]), String::new())
    );

    for (session, preset) in [("app", "anthropic"), ("app+api", "hetzner")] {
        let record = fs::read(run.join(format!("{session}.json"))).unwrap();
        let record: Value = serde_json::from_slice(&record).unwrap();

        assert_eq!(record["environment"]["CLAUDE_PRESET"], preset);
        assert_eq!(record.get("preset"), None);
    }
}

#[test]
fn the_same_repository_and_line_twice_is_named_twice() {
    let l = Launcher::start();
    let app = l.repo("app");
    let session = format!("{app}+api");

    l.add_brief("app+api", "brief-1.md");
    l.add_brief("app+api", "brief-2.md");

    assert_eq!(
        l.exchange(
            format!(
                "{}\n",
                launch_lines(&[
                    (&app, "brief-1.md", Some("api")),
                    (&app, "brief-1.md", None),
                    (&app, "brief-2.md", Some("api"))
                ])
            )
            .as_bytes()
        ),
        reply(
            &[],
            &[
                (&session, "another repository was refused"),
                (&app, "another repository was refused"),
                (&session, "named twice")
            ]
        )
    );
    assert!(l.fx.zenity.prompts().is_empty());
}

#[test]
fn a_line_outside_its_pattern_is_refused_without_a_prompt() {
    let l = Launcher::start();
    let app = l.repo("app");

    for bad in ["API", "-api", "", "a+b", "a/b", &"a".repeat(17)] {
        assert_eq!(
            l.exchange(
                format!("{}\n", launch_lines(&[(&app, "brief-1.md", Some(bad))])).as_bytes()
            ),
            reply(&[], &[(&format!("{app}+{bad}"), "invalid line")]),
            "{bad}"
        );
    }
    assert!(l.fx.zenity.prompts().is_empty());
    assert!(!l.file("systemctl-argv").exists());
}

#[test]
fn a_preset_outside_its_pattern_is_refused_without_a_prompt() {
    let l = Launcher::start();
    let app = l.repo("app");

    for bad in ["-api", "", "a+b", "a/b", "a b", &"a".repeat(33)] {
        let request = serde_json::json!({
            "launch": [{ "repo": app, "brief": "brief-1.md", "preset": bad }]
        })
        .to_string();

        assert_eq!(
            l.exchange(format!("{request}\n").as_bytes()),
            reply(&[], &[(&app, "invalid preset")]),
            "{bad}"
        );
    }
    assert!(l.fx.zenity.prompts().is_empty());
    assert!(!l.file("systemctl-argv").exists());
}

#[test]
fn two_line_sessions_of_one_repository_start_together() {
    let l = Launcher::start();
    let app = l.repo("app");
    let (api, web) = (format!("{app}+api"), format!("{app}+web"));

    for session in ["app+api", "app+web"] {
        l.add_brief(session, "brief-1.md");
        l.jail_appears(&app, session);
    }

    assert_eq!(
        l.task_launch(&launch_lines(&[
            (&app, "brief-1.md", Some("api")),
            (&app, "brief-1.md", Some("web"))
        ])),
        (0, reply(&[&api, &web], &[]), String::new())
    );
    assert_eq!(
        l.used().as_deref(),
        Some("app+api/brief-1.md\napp+web/brief-1.md\n")
    );
}

#[test]
fn a_line_session_starts_beside_the_running_main_session() {
    let l = Launcher::start();
    let app = l.repo("app");

    l.add_brief("app+api", "brief-1.md");
    l.jail_appears(&app, "app");
    l.jail_appears(&app, "app+api");

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md")])),
        (0, reply(&[&app], &[]), String::new())
    );
    assert_eq!(
        l.task_launch(&launch_lines(&[(&app, "brief-1.md", Some("api"))])),
        (0, reply(&[&format!("{app}+api")], &[]), String::new())
    );
}

#[test]
fn a_repository_with_a_line_session_is_named_as_shared() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));

    l.add_brief("app+api", "brief-1.md");
    l.jail_appears(&app, "app+api");
    assert_eq!(
        l.task_launch(&launch_lines(&[(&app, "brief-1.md", Some("api"))]))
            .0,
        0
    );

    l.fx.zenity.set("answer", "1");
    assert_eq!(
        l.exchange(&line(&[(&app, "brief-1.md")])),
        reply(&[], &[(&app, "denied")])
    );
    assert_eq!(
        l.exchange(&line(&[(&lib, "brief-1.md")])),
        reply(&[], &[(&lib, "denied")])
    );

    let prompts = l.fx.zenity.prompts();

    assert_eq!(prompts.len(), 4);
    assert!(
        prompts[2].contains(
            "\n\nSessions of one repository share its checkout and git data, so each\n\
             can change the work of the others.\n\n"
        ),
        "{}",
        prompts[2]
    );
    assert_eq!(
        prompts[3],
        format!(
            "Meta orchestrator \"demo\" asks to start 1 child session.\n\
             Each runs unattended in auto mode with no host-run. Unless the\n\
             SSH agent is off, your key signs commits unasked. A push or login that is\n\
             not approved ahead asks, or is refused under /away.\n\
             \n\
             Each child can read every other repository of the task, untracked\n\
             files included:\n  {app}\n  {lib}\n\n\
             Look at one with claude-attach demo &lt;slug&gt;."
        )
    );
}

#[test]
fn a_main_and_a_line_entry_for_a_new_repository_start_together() {
    let l = discovery_with_claude_json();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));
    let root = l.fx.root.display().to_string();

    l.add_brief("app+api", "brief-1.md");
    l.add_brief("lib_rs+x", "brief-1.md");
    keep_checklist_args(&l);
    l.jail_appears(&app, "app");
    l.jail_appears(&app, "app+api");

    assert_eq!(
        l.task_launch(&launch_lines(&[
            (&app, "brief-1.md", None),
            (&app, "brief-1.md", Some("api"))
        ])),
        (0, reply(&[&app, &format!("{app}+api")], &[]), String::new())
    );
    assert_eq!(l.members(), Some(format!("{app}\n")));
    assert!(l.log.logged(&format!("demo member repo=\"{app}\"")));

    for path in [
        app.clone(),
        format!("{root}/demo.out/app"),
        format!("{root}/demo.out/app+api"),
    ] {
        assert!(trusted(&l, &path), "{path}");
    }

    let args = fs::read_to_string(l.file("checklist-args")).unwrap();
    let args: Vec<&str> = args.split_terminator('\0').collect();

    assert_eq!(
        args[args.len() - 8..],
        [
            "TRUE",
            &app,
            "new",
            "brief-1.md (preset anthropic)",
            "TRUE",
            &format!("{app}+api"),
            "new",
            "brief-1.md (preset anthropic)"
        ]
    );
    assert!(
        l.fx.zenity.prompts()[0].contains("\n1 of 1 repositories are new to the task."),
        "{}",
        l.fx.zenity.prompts()[0]
    );

    // A line entry alone admits its repository with the main session's out directory.
    fs::remove_file(l.file("units")).unwrap();
    l.jail_appears(&lib, "lib_rs+x");
    assert_eq!(
        l.task_launch(&launch_lines(&[(&lib, "brief-1.md", Some("x"))])),
        (0, reply(&[&format!("{lib}+x")], &[]), String::new())
    );
    assert_eq!(l.members(), Some(format!("{app}\n{lib}\n")));

    for session in ["lib_rs", "lib_rs+x"] {
        assert_eq!(mode(l.out(session)), 0o700, "{session}");
    }
}

#[test]
fn a_line_sessions_host_prompt_is_keyed_by_its_session() {
    let fx = Fixture::new();
    let app = fx.repo("projects/app");
    let mut command = fx.command(process::id(), TASK, std::slice::from_ref(&app));

    command
        .env("XDG_RUNTIME_DIR", &fx.short)
        .env("TMUX", "/run/tmux.sock,4242,0")
        .env("TMUX_PANE", "%7")
        .env("CLAUDE_JAIL_TMUX", "1");

    let l = Launcher::run(fx, command, TASK);
    let run = l.fx.run.join(TASK);

    l.add_brief("app+api", "brief-1.md");
    l.jail_appears(&app, "app+api");
    assert_eq!(
        l.task_launch(&launch_lines(&[(&app, "brief-1.md", Some("api"))])),
        (0, reply(&[&format!("{app}+api")], &[]), String::new())
    );

    let calls = l.tmux_calls();
    let start = calls.last().unwrap();

    assert_eq!(start[7], "app+api");
    assert!(
        start.contains(&"CLAUDE_PROMPT_ORIGIN=app+api".into()),
        "{start:?}"
    );

    let held = Flock::lock(
        File::create(run.join("app+api.prompt.lock")).unwrap(),
        FlockArg::LockExclusiveNonblock,
    )
    .unwrap();
    let mut waiting = no_status("app+api", "exited");

    waiting["prompt"] = json!(true);
    // The status reply is the strip's last snapshot, drawn every 2 seconds.
    assert!(wait_until(
        || l.status() == [no_status("app", "exited"), waiting.clone()],
        WAIT
    ));
    drop(held);

    fs::write(l.file("panes"), "0 0 40 100\n1 0 40 200\n").unwrap();
    fs::write(l.file("clients"), "200 app+api\n").unwrap();

    let strip = [
        "set-option",
        "-t",
        "%7",
        "@children",
        "meta | app exited | > app+api exited",
    ]
    .map(String::from);

    assert!(wait_until(
        || call_log(&l.file("strip-calls")).last().map(Vec::as_slice) == Some(&strip[..]),
        WAIT
    ));
}
