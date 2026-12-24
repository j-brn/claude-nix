//! Which running jail units count as a session and block its launch.

use std::fs;

use crate::fixture::{Launcher, block, launch, launch_lines, line, reply, session_unit, unit};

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

    let other_task = format!("{}/other.out/app", l.fx.root.display());

    for stranger in [
        unit(&app),
        session_unit(&app, &l.out("lib_rs")),
        session_unit(&app, &l.out("app+API")),
        session_unit(&app, &l.out("app+")),
        session_unit(&app, &l.out("app_x")),
        session_unit(&app, &other_task),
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
