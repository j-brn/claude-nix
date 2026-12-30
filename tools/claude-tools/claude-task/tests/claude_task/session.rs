//! Which running jail units count as a session and block its launch.

use std::fs;
use std::os::unix::fs::symlink;

use crate::fixture::{
    GENERATED, Launcher, block, launch, launch_lines, line, reply, session_unit, unit,
};

fn other_out(l: &Launcher, task: &str, session: &str) -> String {
    format!("{}/{task}.out/{session}", l.fx.root.display())
}

#[test]
fn a_second_launch_of_a_running_session_is_refused() {
    let l = Launcher::start();
    let app = l.repo("app");
    let session = format!("{app}+api");

    l.add_brief("app+api", "brief-1.md");
    l.add_brief("app+api", "brief-2.md");
    l.jail_appears(&app, "app+api");

    let first = launch_lines(&[(&app, "brief-1.md", Some("api"))]);

    assert_eq!(
        l.task_launch(&first),
        (0, reply(&[&session], &[]), String::new())
    );

    let second = launch_lines(&[(&app, "brief-2.md", Some("api"))]);

    assert_eq!(
        l.task_launch(&second),
        (
            1,
            reply(&[], &[(&session, "its session already runs")]),
            String::new()
        )
    );

    // Every form systemd prints for a bind of the out directory onto itself counts.
    let out = l.out("app+api");

    for unit in [
        block(&format!("{out}:{out}")),
        block(&format!("-{out}:{out}:rbind")),
        block(&format!("-{out}:{out}")),
    ] {
        fs::write(l.file("units"), &unit).unwrap();
        assert_eq!(
            l.exchange(format!("{second}\n").as_bytes()),
            reply(&[], &[(&session, "its session already runs")]),
            "{unit}"
        );
    }
    assert_eq!(l.fx.zenity.prompts().len(), 2);
    assert_eq!(l.used().as_deref(), Some("app+api/brief-1.md\n"));
}

#[test]
fn a_sibling_session_does_not_block_a_launch_but_any_other_jail_does() {
    let l = Launcher::start();
    let app = l.repo("app");
    let request = line(&[(&app, "brief-1.md")]);
    let sibling = session_unit(&app, &l.out("app+api"));

    l.fx.zenity.set("answer", "1");
    fs::write(l.file("units"), &sibling).unwrap();
    assert_eq!(l.exchange(&request), reply(&[], &[(&app, "denied")]));

    for stranger in [
        unit(&app),
        session_unit(&app, &l.out("lib_rs")),
        session_unit(&app, &l.out("app+API")),
        session_unit(&app, &l.out("app+")),
        session_unit(&app, &l.out("app_x")),
        session_unit(&app, &other_out(&l, "other", "lib_rs")),
        session_unit(&app, &format!("{}/sub", l.out("app+api"))),
    ] {
        fs::write(l.file("units"), format!("{sibling}\n{stranger}")).unwrap();
        assert_eq!(
            l.exchange(&request),
            reply(&[], &[(&app, "a jail runs in the repository")]),
            "{stranger}"
        );
    }
    assert_eq!(l.fx.zenity.prompts().len(), 1);
}

#[test]
fn sessions_of_other_tasks_in_the_repository_are_named_and_block_no_launch() {
    let l = Launcher::start();
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));
    let beta = other_out(&l, "beta", "app");
    // A child's jail also binds git directories inside its repository.
    let git = format!("{app}/.git:{app}/.git:rbind {app}/.git/worktrees:{app}/.git/worktrees");
    let units = [
        block(&format!("-{app}:{app}:rbind {git} {beta}:{beta}:rbind")),
        session_unit(&app, &other_out(&l, "alpha-2", "app+api")),
        session_unit(&app, &other_out(&l, "alpha-2", "app+web")),
        session_unit(&app, &other_out(&l, GENERATED, "app")),
        session_unit(&app, &l.out("app+api")),
        session_unit(&l.repo("spare"), &other_out(&l, "gamma", "spare")),
    ];

    symlink(GENERATED, l.fx.root.join("webshop")).unwrap();
    fs::write(l.file("units"), units.join("\n")).unwrap();
    l.jail_appears(&app, "app");
    l.jail_appears(&lib, "lib_rs");

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md"), (&lib, "brief-1.md")])),
        (0, reply(&[&app, &lib], &[]), String::new())
    );

    let prompt = &l.fx.zenity.prompts()[0];

    assert!(
        prompt.contains(&format!(
            "\n\nSessions of one repository share its checkout and git data, so each\n\
             can change the work of the others.\n  \
             {app}: sessions of other tasks: \"alpha-2\", \"beta\", \
             \"webshop\" ({GENERATED})\n\nEach child can"
        )),
        "{prompt}"
    );
}

#[test]
fn only_a_whole_session_of_the_exact_repository_is_shared_across_tasks() {
    let l = Launcher::start();
    let app = l.repo("app");
    let projects = l.fx.repo("projects");
    let request = line(&[(&app, "brief-1.md")]);
    let out = other_out(&l, "other", "app");
    let whole = format!("{app}:{app}:rbind {out}:{out}:rbind");
    let elsewhere = format!("{}/other.out/app", l.fx.base.display());
    let mut refused = vec![
        unit(&app),
        // The same slug, inside the repository and above it.
        session_unit(&format!("{app}/vendor/app"), &out),
        session_unit(&format!("{app}/vendor/app"), &l.out("app+api")),
        session_unit(&projects, &out),
        session_unit(&format!("{app}/"), &out),
        session_unit(&format!("{app}/."), &out),
        session_unit(&format!("{app}/../app"), &out),
        session_unit(&app, &elsewhere),
        block(&format!("{app}:/work:rbind {out}:{out}:rbind")),
        block(&format!("{projects}:{app}:rbind {out}:{out}:rbind")),
        block(&format!("{app}:{app}:rbind {out}:/elsewhere:rbind")),
        block(&format!("{app}:{app}:rbind /elsewhere:{out}:rbind")),
        block(&format!("{whole} /h/a:/h/b:/h/c")),
        block(&format!("{whole} /h/a")),
        block(&format!("h/a:/h/a {whole}")),
    ];

    for task in ["", "Other", "x.out/other", "../other"] {
        refused.push(session_unit(&app, &other_out(&l, task, "app")));
    }

    for session in ["app/sub", "lib_rs"] {
        refused.push(session_unit(&app, &other_out(&l, "other", session)));
    }

    for jail in refused {
        fs::write(l.file("units"), &jail).unwrap();
        assert_eq!(
            l.exchange(&request),
            reply(&[], &[(&app, "a jail runs in the repository")]),
            "{jail}"
        );
    }
    assert!(l.fx.zenity.prompts().is_empty());

    l.fx.zenity.set("answer", "1");
    fs::write(l.file("units"), block(&whole)).unwrap();
    assert_eq!(l.exchange(&request), reply(&[], &[(&app, "denied")]));
}

#[test]
fn a_session_of_another_task_that_starts_during_the_prompt_refuses_nothing() {
    let l = Launcher::start();
    let app = l.repo("app");

    l.fx.zenity.set(
        "hook",
        &format!(
            "printf '%s' '{}' > '{}'\n",
            session_unit(&app, &other_out(&l, "other", "app")),
            l.file("units").display()
        ),
    );
    l.jail_appears(&app, "app");

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md")])),
        (0, reply(&[&app], &[]), String::new())
    );

    let prompts = l.fx.zenity.prompts();

    assert_eq!(prompts.len(), 2);
    assert!(!prompts[0].contains("share its checkout"), "{}", prompts[0]);
}

#[test]
fn only_an_entry_with_the_out_directory_as_source_counts_as_its_session() {
    let l = Launcher::start();
    let app = l.repo("app");
    let request = format!("{}\n", launch_lines(&[(&app, "brief-1.md", Some("api"))]));
    let out = l.out("app+api");
    let entries = [
        format!("{out}_x:{out}_x:rbind"),
        format!("{out}/sub:{out}/sub:rbind"),
        format!("x{out}:x{out}"),
        format!("--{out}:{out}"),
    ];
    let running = [
        format!("{out}:{out}/sub:rbind"),
        format!("{out}:/elsewhere:rbind"),
        format!("{out}:{out}:rbind:x"),
        // A source with a space splits into fragments, and one has the out directory as source.
        format!("/x {out}:{out}:rbind/y:/x {out}:{out}:rbind/y:rbind"),
    ];

    l.add_brief("app+api", "brief-1.md");
    l.fx.zenity.set("answer", "1");

    for entry in &running {
        fs::write(
            l.file("units"),
            block(&format!("{app}:{app}:rbind {entry}")),
        )
        .unwrap();
        assert_eq!(
            l.exchange(request.as_bytes()),
            reply(&[], &[(&format!("{app}+api"), "its session already runs")]),
            "{entry}"
        );
    }

    for entry in &entries {
        fs::write(l.file("units"), block(entry)).unwrap();
        assert_eq!(
            l.exchange(request.as_bytes()),
            reply(&[], &[(&format!("{app}+api"), "denied")]),
            "{entry}"
        );

        // Nor does it make a jail in the repository a session of the task.
        fs::write(
            l.file("units"),
            block(&format!("{app}:{app}:rbind {entry}")),
        )
        .unwrap();
        assert_eq!(
            l.exchange(request.as_bytes()),
            reply(
                &[],
                &[(&format!("{app}+api"), "a jail runs in the repository")]
            ),
            "{entry}"
        );
    }
}

#[test]
fn the_wait_after_the_start_looks_for_the_out_directory() {
    let l = Launcher::start();
    let app = l.repo("app");
    let session = format!("{app}+api");
    let out = l.out("app+api");

    l.add_brief("app+api", "brief-1.md");
    l.add_brief("app+api", "brief-2.md");
    l.add_brief("app+api", "brief-3.md");

    // A unit that binds only the repository is not the started session.
    fs::write(l.file("units.app+api"), unit(&app)).unwrap();
    assert_eq!(
        l.task_launch(&launch_lines(&[(&app, "brief-1.md", Some("api"))])),
        (
            1,
            reply(&[], &[(&session, "no jail unit appeared")]),
            String::new()
        )
    );

    // A unit with the out directory as a source is, even beside an entry that is not whole.
    for (binds, brief) in [
        (format!("{out}:{out}:rbind rel:/x"), "brief-2.md"),
        (format!("/c/x {out}:/elsewhere"), "brief-3.md"),
    ] {
        fs::remove_file(l.file("units")).unwrap();
        fs::write(l.file("units.app+api"), block(&binds)).unwrap();
        assert_eq!(
            l.task_launch(&launch_lines(&[(&app, brief, Some("api"))])),
            (0, reply(&[&session], &[]), String::new()),
            "{binds}"
        );
    }
}

#[test]
fn a_bind_path_that_forges_a_sibling_is_refused() {
    let l = Launcher::start();
    let app = l.repo("app");
    let request = line(&[(&app, "brief-1.md")]);
    let out = l.out("app+api");

    l.fx.zenity.set("answer", "1");

    for (forged, reason) in [
        (
            format!("{app}/x {out}:{out}"),
            "a jail runs in the repository",
        ),
        (
            format!("{app}/x\nBindPaths={out}:{out}"),
            "systemctl failed",
        ),
    ] {
        fs::write(l.file("units"), block(&format!("{forged}:{forged}:rbind"))).unwrap();
        assert_eq!(
            l.exchange(&request),
            reply(&[], &[(&app, reason)]),
            "{forged}"
        );
    }
    assert!(l.fx.zenity.prompts().is_empty());
}

#[test]
fn only_a_sibling_with_every_entry_whole_lets_a_line_session_start() {
    let l = Launcher::start();
    let app = l.repo("app");
    let session = format!("{app}+web");
    let out = l.out("app+api");
    let binds = format!("/nix/store:/nix/store:rbind {app}:{app}:rbind {out}:{out}:rbind");
    let request = launch_lines(&[(&app, "brief-1.md", Some("web"))]);

    l.add_brief("app+web", "brief-1.md");

    for malformed in ["/h/a:/h/b:/h/c", "/h/a", "h/a:/h/a"] {
        fs::write(l.file("units"), block(&format!("{binds} {malformed}"))).unwrap();
        assert_eq!(
            l.task_launch(&request),
            (
                1,
                reply(&[], &[(&session, "a jail runs in the repository")]),
                String::new()
            ),
            "{malformed}"
        );
    }

    // A unit without bind paths blocks nothing.
    fs::write(l.file("units"), format!("{}\n{}", block(""), block(&binds))).unwrap();
    l.jail_appears(&app, "app+web");
    assert_eq!(
        l.task_launch(&request),
        (0, reply(&[&session], &[]), String::new())
    );
}

#[test]
fn a_second_launch_of_a_running_main_session_is_refused() {
    let l = Launcher::start();
    let app = l.repo("app");

    l.add_brief("app", "brief-2.md");
    l.jail_appears(&app, "app");

    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-1.md")])),
        (0, reply(&[&app], &[]), String::new())
    );
    assert_eq!(
        l.task_launch(&launch(&[(&app, "brief-2.md")])),
        (
            1,
            reply(&[], &[(&app, "its session already runs")]),
            String::new()
        )
    );
    assert_eq!(l.used().as_deref(), Some("app/brief-1.md\n"));
}
