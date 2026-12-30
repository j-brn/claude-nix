//! Launch requests refused for what the host finds in the repositories and the runtime directory.

use std::fs;
use std::os::unix::fs::PermissionsExt;

use crate::fixture::{Fixture, Launcher, TASK, block, launch, line, mode, reply, unit};

#[test]
fn a_brief_that_reads_as_an_option_is_denied_without_a_prompt() {
    let l = Launcher::start();
    let app = l.repo("app");

    fs::write(l.fx.root.join(TASK).join("repos/app/-x.md"), "# brief\n").unwrap();

    assert_eq!(
        l.task_launch(&launch(&[(&app, "-x.md")])),
        (1, reply(&[], &[(&app, "denied")]), String::new())
    );
    assert!(
        l.log
            .logged(&format!("demo denied reason=\"denied\" repos=\"{app}\""))
    );
    assert!(l.fx.zenity.prompts().is_empty());
    assert!(!l.fx.base.join("args").exists());
    assert!(l.tmux_calls().is_empty());
}

#[test]
fn a_repository_named_with_a_trailing_slash_is_not_canonical() {
    let l = Launcher::spawn(&["projects/app/"]);
    let app = format!("{}/", l.repo("app"));

    assert_eq!(
        l.exchange(&line(&[(&app, "brief-1.md")])),
        reply(&[], &[(&app, "not canonical")])
    );
}

#[test]
fn a_jail_bound_on_an_ancestor_is_refused() {
    let l = Launcher::start();
    let app = l.repo("app");
    let projects = l.fx.repo("projects");
    let request = line(&[(&app, "brief-1.md")]);

    fs::write(l.file("units"), unit(&projects)).unwrap();
    assert_eq!(
        l.exchange(&request),
        reply(&[], &[(&app, "a jail runs in the repository")])
    );

    fs::write(l.file("units"), unit(&format!("{app}/vendor/nested"))).unwrap();
    assert_eq!(
        l.exchange(&request),
        reply(&[], &[(&app, "a jail runs in the repository")])
    );

    // Sources that only share a string prefix are neither above nor inside it,
    // and an empty source matches nothing.
    fs::write(
        l.file("units"),
        [
            unit(&format!("{projects}/ap")),
            unit(&format!("{app}-other")),
            unit(""),
        ]
        .join("\n"),
    )
    .unwrap();
    l.fx.zenity.set("answer", "1");
    assert_eq!(l.exchange(&request), reply(&[], &[(&app, "denied")]));
}

#[test]
fn an_unusable_runtime_directory_spends_nothing() {
    let l = Launcher::start();
    let app = l.repo("app");
    let run = l.fx.run.join(TASK);

    fs::create_dir_all(&run).unwrap();
    fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md")])),
        (
            1,
            reply(&[], &[(&app, "runtime directory unusable")]),
            String::new()
        )
    );
    assert_eq!(l.used(), None);
    assert!(l.tmux_calls().is_empty());
}

#[test]
fn a_leftover_temporary_record_does_not_set_the_mode() {
    let l = Launcher::start();
    let app = l.repo("app");
    let run = l.fx.run.join(TASK);
    let tmp = run.join("app.json.tmp");

    fs::create_dir_all(&run).unwrap();
    fs::set_permissions(&run, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(&tmp, "stale").unwrap();
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644)).unwrap();
    l.jail_appears(&app, "app");

    assert_eq!(l.task_launch(&launch(&[(&app, "brief-1.md")])).0, 0);
    assert_eq!(mode(run.join("app.json")), 0o600);
    assert!(!tmp.exists());
}

#[test]
fn a_jail_started_during_the_prompt_is_refused() {
    let l = Launcher::start();
    let app = l.repo("app");

    l.fx.zenity.set(
        "hook",
        &format!(
            "printf '%s' '{}' > '{}'\n",
            unit(&app),
            l.file("units").display()
        ),
    );

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md")])),
        (
            1,
            reply(&[], &[(&app, "a jail runs in the repository")]),
            String::new()
        )
    );
    assert_eq!(l.fx.zenity.prompts().len(), 2);
    assert!(l.tmux_calls().is_empty());
    assert_eq!(l.used(), None);
    assert!(!l.fx.run.exists());

    let lib = l.repo("lib.rs");

    fs::remove_file(l.file("units")).unwrap();
    l.fx.zenity.set("selection", &format!("{app}\n"));

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")])),
        (
            1,
            reply(
                &[],
                &[
                    (&app, "a jail runs in the repository"),
                    (&lib, "deselected")
                ]
            ),
            String::new()
        )
    );
    assert!(l.tmux_calls().is_empty());
    assert_eq!(l.used(), None);
}

#[test]
fn an_unusable_task_repository_refuses_the_request() {
    let l = Launcher::start();
    let app = l.repo("app");
    let git = l.fx.base.join("projects/lib.rs/.git");
    let request = line(&[(&app, "brief-1.md")]);
    let unusable = reply(&[], &[(&app, "a task repository is unusable")]);

    fs::remove_file(git.join("HEAD")).unwrap();
    assert_eq!(l.exchange(&request), unusable);

    fs::remove_dir(&git).unwrap();
    fs::write(&git, "nonsense\n").unwrap();
    assert_eq!(l.exchange(&request), unusable);
    assert!(l.fx.zenity.prompts().is_empty());

    // A linked worktree's .git file passes.
    fs::write(&git, "gitdir: /elsewhere\n").unwrap();
    l.fx.zenity.set("answer", "1");
    assert_eq!(l.exchange(&request), reply(&[], &[(&app, "denied")]));
}

#[test]
fn a_repository_inside_a_git_directory_is_refused() {
    let l = Launcher::serve(Fixture::new(), &[]);
    let app = l.repo("app");
    let worktree = format!("{app}/.git/worktrees/app");
    let bare = l.repo("app.git");
    let out = format!("{}/other.out/app", l.fx.root.display());

    for repo in [&worktree, &bare] {
        fs::create_dir_all(repo).unwrap();
        fs::write(format!("{repo}/.git"), "gitdir: /elsewhere\n").unwrap();
    }
    // A child's jail binds each git directory of a worktree onto itself.
    fs::write(
        l.file("units"),
        block(&format!(
            "{app}:{app}:rbind {worktree}:{worktree}:rbind {out}:{out}:rbind"
        )),
    )
    .unwrap();
    l.add_brief("app_git", "brief-1.md");
    l.fx.zenity.set("answer", "1");

    for repo in [&worktree, &format!("{app}/.git/missing/app")] {
        assert_eq!(
            l.exchange(&line(&[(repo, "brief-1.md")])),
            reply(&[], &[(repo, "not a git repository")])
        );
    }
    assert!(l.fx.zenity.prompts().is_empty());

    assert_eq!(
        l.exchange(&line(&[(&bare, "brief-1.md")])),
        reply(&[], &[(&bare, "denied")])
    );
}
