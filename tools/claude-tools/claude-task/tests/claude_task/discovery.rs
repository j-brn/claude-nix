use std::path::Path;
use std::{fs, process};

use crate::fixture::{
    Fixture, Launcher, TASK, discovery_with_claude_json, launch, line, mode, reply, trusted,
};

#[test]
fn discovery_admits_a_new_repository_after_the_prompt() {
    let l = discovery_with_claude_json();
    let (app, lib, spare) = (l.repo("app"), l.repo("lib.rs"), l.repo("spare"));
    let root = l.fx.root.display().to_string();

    l.jail_appears(&app, "app");
    l.jail_appears(&lib, "lib_rs");

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")])),
        (0, reply(&[&app, &lib], &[]), String::new())
    );
    assert_eq!(l.members(), Some(format!("{app}\n{lib}\n")));
    assert_eq!(mode(l.fx.root.join("demo.state/repos")), 0o600);

    for slug in ["app", "lib_rs"] {
        assert_eq!(mode(l.fx.root.join(format!("demo.out/{slug}"))), 0o700);
    }

    for path in [
        app.clone(),
        lib.clone(),
        format!("{root}/demo.out/app"),
        format!("{root}/demo.out/lib_rs"),
    ] {
        assert!(trusted(&l, &path), "{path}");
    }

    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(l.fx.run.join("demo/app.json")).unwrap()).unwrap();

    assert_eq!(
        record["environment"]["CLAUDE_BIND_RO"],
        format!("{lib}:{root}/demo")
    );
    assert_eq!(
        l.fx.zenity.prompts()[0],
        "Meta orchestrator \"demo\" asks to start 2 child sessions.\n\
         Each runs unattended in auto mode with no host-run. Unless the\n\
         SSH agent is off, your key signs commits unasked. A push or login that is\n\
         not approved ahead asks, or is refused under /away.\n\
         \n\
         2 of 2 repositories are new to the task. Starting one records folder\n\
         trust for it in ~/.claude.json and lets every later child of the task\n\
         read it, untracked files included.\n\
         \n\
         Each child can read every other repository of the task, untracked\n\
         files included:\n  none yet\n\n\
         Look at one with claude-attach demo &lt;slug&gt;."
    );

    for repo in [&app, &lib] {
        assert!(l.log.logged(&format!("demo member repo=\"{repo}\"")));
    }

    // The host's member list, not the request, decides what the checklist marks as new.
    fs::write(l.fx.root.join("demo/repos/app/brief-2.md"), "# brief\n").unwrap();
    fs::remove_file(l.file("units")).unwrap();
    l.fx.zenity.set("answer", "1");

    assert_eq!(
        l.exchange(&line(&[(&app, "brief-2.md"), (&spare, "brief-1.md")])),
        reply(&[], &[(&app, "denied"), (&spare, "denied")])
    );

    let args = l.fx.zenity.args();
    let prompt = &l.fx.zenity.prompts()[2];

    assert_eq!(
        args[args.len() - 8..],
        [
            "TRUE",
            &app,
            "",
            "brief-2.md (preset anthropic)",
            "TRUE",
            &spare,
            "new",
            "brief-1.md (preset anthropic)"
        ]
    );
    assert!(
        prompt.contains("\n1 of 2 repositories are new to the task.")
            && prompt.contains(&format!("files included:\n  {app}\n  {lib}\n\n")),
        "{prompt}"
    );
    assert_eq!(l.members(), Some(format!("{app}\n{lib}\n")));
    assert!(!l.fx.root.join("demo.out/spare").exists());
}

#[test]
fn discovery_admits_only_the_checked_new_repository() {
    let l = discovery_with_claude_json();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));
    let out = format!("{}/demo.out", l.fx.root.display());

    l.jail_appears(&app, "app");
    l.fx.zenity.set("selection", &format!("{app}\n"));

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")])),
        (1, reply(&[&app], &[(&lib, "deselected")]), String::new())
    );
    assert_eq!(l.members(), Some(format!("{app}\n")));
    assert!(Path::new(&format!("{out}/app")).is_dir());
    assert!(!Path::new(&format!("{out}/lib_rs")).exists());
    assert!(trusted(&l, &app) && trusted(&l, &format!("{out}/app")));
    assert!(!trusted(&l, &lib) && !trusted(&l, &format!("{out}/lib_rs")));
}

#[test]
fn discovery_admits_nothing_when_the_question_is_denied() {
    let l = discovery_with_claude_json();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));
    let out = format!("{}/demo.out", l.fx.root.display());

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
    assert_eq!(l.fx.zenity.prompts().len(), 2);
    assert_eq!(l.members(), None);
    assert!(!Path::new(&format!("{out}/app")).exists());
    assert!(!trusted(&l, &app) && !trusted(&l, &format!("{out}/app")));
    assert_eq!(l.used(), None);
}

#[test]
fn discovery_answers_alike_for_existing_and_missing_paths_outside_the_projects_directory() {
    let l = Launcher::spawn(&[]);
    let (stray, missing) = (l.fx.repo("outside/stray"), l.fx.repo("outside/missing"));
    let outside = "outside the projects directory";

    assert_eq!(
        l.exchange(&line(&[(&stray, "brief-1.md"), (&missing, "brief-1.md")])),
        reply(&[], &[(&stray, outside), (&missing, outside)])
    );
    assert!(l.fx.zenity.prompts().is_empty());
}

#[test]
fn discovery_refuses_a_slug_clash_or_nesting_without_a_prompt() {
    let fx = Fixture::new();

    for repo in [
        "projects/other/app",
        "projects/other/spare",
        "projects/app/inner",
        "projects/spare/sub",
    ] {
        fs::create_dir_all(fx.base.join(repo).join(".git")).unwrap();
        fs::write(
            fx.base.join(repo).join(".git/HEAD"),
            "ref: refs/heads/main\n",
        )
        .unwrap();
    }
    fs::write(
        fx.root.join(format!("{TASK}.state/repos")),
        format!("{}\n", fx.repo("projects/app")),
    )
    .unwrap();

    let l = Launcher::serve(fx, &[]);
    let (spare, other_app, other_spare, inner, sub) = (
        l.repo("spare"),
        l.repo("other/app"),
        l.repo("other/spare"),
        l.repo("app/inner"),
        l.repo("spare/sub"),
    );
    let other = "another repository was refused";

    for (entries, refused) in [
        (
            vec![(other_app.as_str(), "brief-1.md")],
            vec![(other_app.as_str(), "slug already used in the task")],
        ),
        (
            vec![(inner.as_str(), "brief-1.md")],
            vec![(inner.as_str(), "nested with a task repository")],
        ),
        (
            vec![("/x y", "brief-1.md")],
            vec![("/x y", "invalid repository path")],
        ),
        (
            vec![(&spare, "brief-1.md"), (&other_spare, "brief-1.md")],
            vec![
                (&spare, other),
                (&other_spare, "slug already used in the task"),
            ],
        ),
        (
            vec![(&spare, "brief-1.md"), (&sub, "brief-1.md")],
            vec![(&spare, other), (&sub, "nested with a task repository")],
        ),
    ] {
        assert_eq!(l.exchange(&line(&entries)), reply(&[], &refused));
    }
    assert!(l.fx.zenity.prompts().is_empty());
    assert_eq!(l.members(), Some(format!("{}\n", l.repo("app"))));
    assert!(!l.fx.root.join("demo.out/spare").exists());
}

#[test]
fn a_failed_member_record_refuses_and_admits_nothing() {
    let l = Launcher::spawn(&[]);
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));
    let state = l.fx.root.join("demo.state/repos");

    fs::create_dir(&state).unwrap();
    l.jail_appears(&app, "app");
    l.fx.zenity.set("selection", &format!("{app}\n"));

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")])),
        (
            1,
            reply(
                &[],
                &[(&app, "could not record the members"), (&lib, "deselected")]
            ),
            String::new()
        )
    );
    assert!(l.log.logged(&format!(
        "demo refused repo=\"{lib}\" reason=\"deselected\""
    )));
    assert!(!l.log.lines().iter().any(|line| line.contains(" member ")));
    assert_eq!(l.used(), None);
    assert!(l.tmux_calls().is_empty());

    fs::remove_dir(&state).unwrap();
    l.fx.zenity.set("answer", "1");

    assert_eq!(
        l.exchange(&line(&[(&app, "brief-1.md")])),
        reply(&[], &[(&app, "denied")])
    );

    let prompt = l.fx.zenity.prompts().pop().unwrap();

    assert!(
        prompt.contains("\n1 of 1 repositories are new to the task.")
            && prompt.contains("files included:\n  none yet\n"),
        "{prompt}"
    );
    assert!(!state.exists());
}

#[test]
fn a_restarted_discovery_launcher_reloads_the_members() {
    let fx = Fixture::new();
    let state = fx.root.join(format!("{TASK}.state/repos"));

    fs::write(&state, "relative\n").unwrap();

    let output = fx.command(process::id(), TASK, &[]).output().unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!(
            "claude-task: {}: invalid repository \"relative\"\n",
            state.display()
        )
    );

    fs::write(&state, format!("{}\n", fx.repo("projects/app"))).unwrap();

    let l = Launcher::serve(fx, &[]);
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));

    l.fx.zenity.set("answer", "1");

    assert_eq!(
        l.exchange(&line(&[(&app, "brief-1.md"), (&lib, "brief-1.md")])),
        reply(&[], &[(&app, "denied"), (&lib, "denied")])
    );

    let args = l.fx.zenity.args();
    let prompt = &l.fx.zenity.prompts()[0];

    assert_eq!(
        args[args.len() - 8..],
        [
            "TRUE",
            &app,
            "",
            "brief-1.md (preset anthropic)",
            "TRUE",
            &lib,
            "new",
            "brief-1.md (preset anthropic)"
        ]
    );
    assert!(
        prompt.contains("\n1 of 2 repositories are new to the task.")
            && prompt.contains(&format!("files included:\n  {app}\n\n")),
        "{prompt}"
    );
}
