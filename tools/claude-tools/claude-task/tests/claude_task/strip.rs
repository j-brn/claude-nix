use std::fs::File;
use std::os::unix::fs::symlink;
use std::{fs, process};

use nix::fcntl::{Flock, FlockArg};
use serde_json::json;
use test_support::{WAIT, wait_until};

use crate::fixture::{Fixture, GENERATED, Launcher, TASK, call_log, name_request};

#[test]
fn a_launcher_in_a_private_tmux_draws_the_strip_on_its_pane() {
    let fx = Fixture::new();
    let repos = [fx.repo("projects/app"), fx.repo("projects/lib.rs")];
    let mut command = fx.command(process::id(), TASK, &repos);
    let run = fx.run.join(TASK);

    command
        .env("XDG_RUNTIME_DIR", &fx.short)
        .env("TMUX", "/run/tmux.sock,4242,0")
        .env("TMUX_PANE", "%7")
        .env("CLAUDE_JAIL_TMUX", "1");

    let l = Launcher::run(fx, command, TASK);
    let strip = |line: &str| {
        ["set-option", "-t", "%7", "@children", line]
            .map(String::from)
            .to_vec()
    };

    assert!(wait_until(
        || call_log(&l.file("strip-calls")).last()
            == Some(&strip("> meta | app exited | lib_rs exited")),
        WAIT
    ));

    let held = Flock::lock(
        File::create(run.join("lib_rs.prompt.lock")).unwrap(),
        FlockArg::LockExclusiveNonblock,
    )
    .unwrap();

    fs::write(l.file("live.app"), "").unwrap();
    l.write_status(
        "app",
        b"updated: x\n\
          setup | done | abc123\n\
          #[fg=red]x | working | -\n\
          strip | waiting | -\n",
    );

    assert!(wait_until(
        || call_log(&l.file("strip-calls")).last()
            == Some(&strip("> meta | app waiting 1/2 | lib_rs prompt")),
        WAIT
    ));
    // F12 steps from the meta session to the first running session.
    let calls = call_log(&l.file("strip-calls"));
    let next = &calls[calls.len() - 2];

    assert_eq!(*next, ["set-option", "-t", "%7", "@next", "app"]);
    assert!(wait_until(|| l.status()[1]["prompt"] == json!(true), WAIT));
    drop(held);
    assert!(wait_until(
        || call_log(&l.file("strip-calls")).last()
            == Some(&strip("> meta | app waiting 1/2 | lib_rs exited")),
        WAIT
    ));
    assert!(l.status().iter().all(|row| row["prompt"] == json!(false)));
}

#[test]
fn a_child_holding_a_prompt_lock_gets_no_screen_capture() {
    let fx = Fixture::new();
    let repos = [fx.repo("projects/app")];
    let mut command = fx.command(process::id(), TASK, &repos);
    let run = fx.run.join(TASK);

    command
        .env("XDG_RUNTIME_DIR", &fx.short)
        .env("TMUX", "/run/tmux.sock,4242,0")
        .env("TMUX_PANE", "%7")
        .env("CLAUDE_JAIL_TMUX", "1");

    let l = Launcher::run(fx, command, TASK);
    let captures = || {
        call_log(&l.file("session-calls"))
            .iter()
            .filter(|call| call.get(2).is_some_and(|word| word == "capture-pane"))
            .count()
    };
    let prompts = || {
        let shown =
            ["set-option", "-t", "%7", "@children", "> meta | app prompt"].map(String::from);

        call_log(&l.file("strip-calls"))
            .iter()
            .filter(|call| **call == shown)
            .count()
    };

    fs::write(l.file("live.app"), "").unwrap();
    assert!(wait_until(|| captures() > 0, WAIT));

    let held = Flock::lock(
        File::create(run.join("app.prompt.lock")).unwrap(),
        FlockArg::LockExclusiveNonblock,
    )
    .unwrap();

    assert!(wait_until(|| prompts() >= 2, WAIT));

    let seen = captures();
    let ticks = prompts();

    assert!(wait_until(|| prompts() > ticks, WAIT));
    assert_eq!(captures(), seen);
    drop(held);
}

#[test]
fn the_strip_and_the_panel_show_the_name_beside_the_id_once_it_is_registered() {
    let fx = Fixture::new();
    let mut command = fx.generated();

    // A link made by hand under a name no task can have.
    symlink(GENERATED, fx.root.join("Alpha")).unwrap();
    command
        .env("XDG_RUNTIME_DIR", &fx.short)
        .env("TMUX", "/run/tmux.sock,4242,0")
        .env("TMUX_PANE", "%7")
        .env("CLAUDE_JAIL_TMUX", "1");

    let l = Launcher::run(fx, command, GENERATED);
    let panel = l.fx.run.join(GENERATED).join("panel");
    let shows = |line: &str, header: &str| {
        let strip = ["set-option", "-t", "%7", "@children", line].map(String::from);

        wait_until(
            || {
                call_log(&l.file("strip-calls")).last() == Some(&strip.to_vec())
                    && fs::read_to_string(&panel).is_ok_and(|text| text.starts_with(header))
            },
            WAIT,
        )
    };

    assert!(shows(
        "> meta | app exited",
        "Hv||||meta\nSc\nH-|not launched|||app\n"
    ));
    assert_eq!(l.task_launch(&name_request("alpha")).0, 0);
    assert!(shows(
        &format!("> meta alpha ({GENERATED}) | app exited"),
        &format!("Hv||||meta  alpha\nNc|{GENERATED}\nSc\nH-|not launched|||app\n")
    ));
}

#[test]
fn the_strip_and_the_panel_show_a_still_child_with_running_work_as_busy() {
    let l = Launcher::meta(&["projects/app"]);

    fs::write(
        l.fx.root.join(format!("{TASK}.state/used")),
        "app/brief-1.md\n",
    )
    .unwrap();
    l.write_status("app", b"build | working | -\n");
    fs::write(format!("{}/agents", l.out("app")), "shell | nix build\n").unwrap();
    fs::write(l.file("live.app"), "").unwrap();

    assert!(
        l.shows_panel("Hv||||meta\nSc\nH-|busy|0|1|app\nPl|working|build|\nA-|shell|nix build\n"),
        "{}",
        l.panel()
    );
    assert!(wait_until(
        || call_log(&l.file("strip-calls")).last()
            == Some(
                &[
                    "set-option",
                    "-t",
                    "%7",
                    "@children",
                    "> meta | app busy 0/1"
                ]
                .map(String::from)
                .to_vec()
            ),
        WAIT
    ));
}

#[test]
fn the_strip_names_the_child_the_view_shows() {
    let fx = Fixture::new();
    let repos = [fx.repo("projects/app"), fx.repo("projects/lib.rs")];
    let mut command = fx.command(process::id(), TASK, &repos);
    let sock = fx.run.join(TASK).join("tmux.sock").display().to_string();

    command
        .env("XDG_RUNTIME_DIR", &fx.short)
        .env("TMUX", "/run/tmux.sock,4242,0")
        .env("TMUX_PANE", "%7")
        .env("CLAUDE_JAIL_TMUX", "1");
    // The meta orchestrator's pane and the view window's pane.
    fs::write(fx.short.join("panes"), "0 0 40 100\n1 0 40 200\n").unwrap();

    let l = Launcher::run(fx, command, TASK);
    let clients = |text: &str| fs::write(l.file("clients"), text).unwrap();
    let shows = |line: &str| {
        let strip = ["set-option", "-t", "%7", "@children", line].map(String::from);

        wait_until(
            || call_log(&l.file("strip-calls")).last().map(Vec::as_slice) == Some(&strip[..]),
            WAIT,
        )
    };

    // The client attached from another terminal is not the view's.
    clients("300 app\n200 lib_rs\n");
    assert!(shows("meta | app exited | > lib_rs exited"));

    // A prompt session or a session of no member never shows its name.
    for session in ["claude-prompt-1", "x#[fg=red]", "stray", "app ", "(prompt)"] {
        clients(&format!("300 app\n200 {session}\n"));
        assert!(
            shows("meta | app exited | lib_rs exited | view: (prompt)"),
            "{session}"
        );
        clients("200 lib_rs\n");
        assert!(shows("meta | app exited | > lib_rs exited"));
    }

    // A view whose client is not attached, or a dead view pane, marks no session.
    clients("300 app\n");
    assert!(shows("meta | app exited | lib_rs exited"));
    clients("200 lib_rs\n");
    assert!(shows("meta | app exited | > lib_rs exited"));
    fs::write(l.file("panes"), "0 0 40 100\n1 0 40 \n").unwrap();
    assert!(shows("meta | app exited | lib_rs exited"));
    assert_eq!(
        call_log(&l.file("view-calls")).last().unwrap()[0],
        "list-panes"
    );

    // Without window 1 the task server is not asked, however many panes window 0 has.
    fs::write(l.file("panes"), "0 0 40 100\n0 1 30 150\n").unwrap();
    assert!(shows("> meta | app exited | lib_rs exited"));
    assert_eq!(
        call_log(&l.file("view-calls")).last().unwrap()[0],
        "list-panes"
    );

    let calls = call_log(&l.file("view-calls"));

    assert!(
        calls.contains(
            &[
                "list-panes",
                "-s",
                "-t",
                "%7",
                "-F",
                "#{window_index} #{==:#{pane_id},#{@panel}} #{pane_height} #{?pane_dead,,#{pane_pid}}"
            ]
            .map(String::from)
            .to_vec()
        )
    );
    assert!(
        calls.contains(
            &[
                "-S",
                &sock,
                "list-clients",
                "-F",
                "#{client_pid} #{session_name}"
            ]
            .map(String::from)
            .to_vec()
        )
    );
    assert!(l.status().iter().all(|row| row["session"] == "exited"));
}

#[test]
fn a_signal_on_the_draw_channel_redraws_at_once() {
    let start = |signals: &str, args: &[&str]| {
        let fx = Fixture::new();
        let repos = [fx.repo("projects/app"), fx.repo("projects/lib.rs")];
        let mut command = fx.command(process::id(), TASK, &repos);

        command
            .args(args)
            .env("XDG_RUNTIME_DIR", &fx.short)
            .env("TMUX", "/run/tmux.sock,4242,0")
            .env("TMUX_PANE", "%7")
            .env("CLAUDE_JAIL_TMUX", "1");
        fs::create_dir_all(fx.short.join(signals)).unwrap();

        Launcher::run(fx, command, TASK)
    };
    let strip = |l: &Launcher| call_log(&l.file("strip-calls"));
    let draws = |l: &Launcher| {
        strip(l)
            .iter()
            .filter(|call| call[3] == "@children")
            .count()
    };
    let waits = |l: &Launcher| call_log(&l.file("wait-calls"));

    // No periodic draw comes within the test, so every draw after the first answers a signal.
    // A signal that was pending when the launcher started only causes a draw.
    let l = start("signals/draw", &["--draw-interval", "3600"]);

    assert!(wait_until(|| draws(&l) == 2, WAIT));
    assert!(wait_until(|| waits(&l).len() == 2, WAIT));
    assert_eq!(waits(&l)[0], ["wait-for", "claude-task-draw"]);
    assert!(l.tmux_calls().is_empty());

    fs::write(l.file("live.app"), "").unwrap();
    fs::create_dir(l.file("signals/draw")).unwrap();

    assert!(wait_until(|| draws(&l) > 2, WAIT));
    assert_eq!(
        strip(&l)[4..],
        [
            ["set-option", "-t", "%7", "@next", "app"],
            [
                "set-option",
                "-t",
                "%7",
                "@children",
                "> meta | app running | lib_rs exited"
            ]
        ]
    );

    let l = start("signals", &[]);

    assert!(wait_until(|| draws(&l) > 2, WAIT));
    assert!(wait_until(|| waits(&l).len() == 1, WAIT));

    // A refused wait ends the thread instead of repeating it.
    fs::remove_dir(l.file("signals")).unwrap();

    let drawn = draws(&l);

    assert!(wait_until(|| draws(&l) > drawn + 1, WAIT));
    assert_eq!(waits(&l).len(), 1);
}
