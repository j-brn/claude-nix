use std::fs::{DirBuilder, File};
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::path::Path;
use std::time::{Duration, SystemTime};
use std::{fs, thread};

use serde_json::json;
use test_support::{WAIT, bash, install_executable, wait_until};

use crate::attach_terminal::Server;
use crate::fixture::{Fixture, Launcher, TASK, call_log, hold_prompt, reply};

const IDLE: &str = "Done.\n╭──────────────╮\n│ >            │\n╰──────────────╯\n";

const PASTED: &str = "Done.\n╭──────────────╮\n│ > continue   │\n╰──────────────╯\n";

const AGENTS_SCREEN: &str = "  Your session moved to the background · enter to open\n\
                             ❯ continue\n  enter to create · esc twice to clear\n";

pub(crate) fn backdate(path: &Path, seconds: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(seconds))
        .unwrap();
}

impl Launcher {
    /// Makes `session` a running child that has sat at its prompt for 700 seconds: a
    /// `working` package in its `status.md`, an `agents` file, the main transcript in its
    /// `view` file and `IDLE` on its pane.
    fn stall(&self, session: &str) {
        let status = self.status_file(session);
        let agents = status.with_file_name("agents");

        fs::write(
            &status,
            "updated: 2026-12-18T10:00:00Z\nnudge | working | -\n",
        )
        .unwrap();
        fs::write(&agents, "").unwrap();
        fs::write(status.with_file_name("view"), "main").unwrap();
        backdate(&status, 700);
        backdate(&agents, 700);
        fs::write(self.file(&format!("live.{session}")), "").unwrap();
        fs::write(self.file(&format!("screen.{session}")), IDLE).unwrap();
    }

    fn nudge(&self, session: &str) -> String {
        self.exchange(format!("{}\n", json!({ "nudge": session })).as_bytes())
    }

    /// The task server's tmux calls past the first `skip`, without the socket arguments.
    fn task_calls(&self, skip: usize) -> Vec<Vec<String>> {
        self.tmux_calls()
            .into_iter()
            .skip(skip)
            .map(|call| call[2..].to_vec())
            .collect()
    }
}

fn calls(calls: &[&[&str]]) -> Vec<Vec<String>> {
    calls
        .iter()
        .map(|call| call.iter().map(|arg| arg.to_string()).collect())
        .collect()
}

fn nudged(session: &str) -> String {
    reply(&[session], &[])
}

fn nudge_refused(session: &str, reason: &str) -> String {
    reply(&[], &[(session, reason)])
}

fn mode_check(session: &str) -> Vec<String> {
    [
        "display-message",
        "-p",
        "-t",
        &format!("%{session}"),
        "#{pane_in_mode}",
    ]
    .map(String::from)
    .to_vec()
}

#[test]
fn a_nudge_for_a_session_outside_the_task_touches_no_pane() {
    let l = Launcher::start();

    l.stall("spare");
    l.stall("app+api");

    for session in ["spare", "app+api", "meta"] {
        assert_eq!(
            l.task_launch(&json!({ "nudge": session }).to_string()),
            (
                1,
                nudge_refused(session, "not a session of this task"),
                String::new()
            )
        );
    }

    assert!(call_log(&l.file("session-calls")).is_empty());
    assert!(l.tmux_calls().is_empty());
    assert!(l.log.logged(&format!(
        "{TASK} refused session=\"meta\" reason=\"not a session of this task\""
    )));
}

#[test]
fn a_nudge_for_an_exited_session_is_refused() {
    let l = Launcher::start();

    l.stall("app");
    fs::remove_file(l.file("live.app")).unwrap();

    assert_eq!(l.nudge("app"), nudge_refused("app", "not running"));
    assert!(l.tmux_calls().is_empty());
}

#[test]
fn a_nudge_for_a_child_that_waits_on_a_host_prompt_is_refused() {
    let l = Launcher::start();

    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(l.fx.run.join(TASK))
        .unwrap();

    let _held = hold_prompt(&l, "app");

    l.stall("app");

    assert_eq!(
        l.nudge("app"),
        nudge_refused("app", "waits on a host prompt")
    );
    assert!(l.tmux_calls().is_empty());
}

#[test]
fn a_nudge_for_a_child_without_a_status_file_is_refused() {
    let l = Launcher::start();

    l.stall("app");
    fs::remove_file(l.status_file("app")).unwrap();

    assert_eq!(l.nudge("app"), nudge_refused("app", "no status.md"));
    assert!(l.tmux_calls().is_empty());
}

#[test]
fn a_nudge_needs_a_working_package_old_files_no_open_decision_and_no_stop() {
    let l = Launcher::start();
    let status = l.status_file("app");
    let out = status.parent().unwrap().to_owned();
    let inbox = l.task_file("repos/app/in");

    l.stall("app");
    fs::create_dir(&inbox).unwrap();

    backdate(&status, 500);
    assert_eq!(l.nudge("app"), nudge_refused("app", "not stalled"));

    fs::write(&status, "nudge | waiting | -\nother | done | -\n").unwrap();
    backdate(&status, 700);
    assert_eq!(l.nudge("app"), nudge_refused("app", "not stalled"));

    fs::write(&status, "nudge | working | -\n").unwrap();
    backdate(&status, 700);
    backdate(&out.join("agents"), 500);
    assert_eq!(l.nudge("app"), nudge_refused("app", "not stalled"));

    fs::remove_file(out.join("agents")).unwrap();
    assert_eq!(l.nudge("app"), nudge_refused("app", "not stalled"));
    fs::write(out.join("agents"), "").unwrap();

    File::options()
        .write(true)
        .open(out.join("agents"))
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(3600))
        .unwrap();
    assert_eq!(l.nudge("app"), nudge_refused("app", "not stalled"));

    // While the file lists running work its limit is an hour.
    fs::write(out.join("agents"), "shell | nix build\n").unwrap();
    backdate(&out.join("agents"), 3570);
    assert_eq!(l.nudge("app"), nudge_refused("app", "not stalled"));

    fs::write(out.join("decision-1.md"), "").unwrap();
    backdate(&out.join("agents"), 3600);
    assert_eq!(l.nudge("app"), nudge_refused("app", "has an open decision"));

    fs::write(out.join("agents"), "").unwrap();
    backdate(&out.join("agents"), 700);
    assert_eq!(l.nudge("app"), nudge_refused("app", "has an open decision"));

    fs::write(inbox.join("answer-1.md"), "").unwrap();
    fs::write(inbox.join("stop.md"), "").unwrap();
    assert_eq!(l.nudge("app"), nudge_refused("app", "stop requested"));

    assert!(l.tmux_calls().is_empty());

    fs::remove_file(inbox.join("stop.md")).unwrap();
    fs::write(l.file("copy-mode.app"), "").unwrap();
    assert_eq!(l.nudge("app"), nudge_refused("app", "pane in copy mode"));

    fs::remove_file(l.file("copy-mode.app")).unwrap();
    fs::write(l.file("fail.pane_in_mode"), "").unwrap();
    assert_eq!(l.nudge("app"), nudge_refused("app", "pane in copy mode"));

    // Without an answer to the lookup of Claude's pane there is no pane to ask about.
    fs::write(l.file("fail.display-message"), "").unwrap();
    assert_eq!(l.nudge("app"), nudge_refused("app", "not running"));
    assert_eq!(l.task_calls(0), [mode_check("app"), mode_check("app")]);
}

#[test]
fn a_nudge_while_the_screen_changed_recently_pastes_nothing() {
    let l = Launcher::start();

    l.stall("app");

    // The first look only starts the screen clock.
    assert_eq!(
        l.nudge("app"),
        nudge_refused("app", "screen changed recently")
    );
    assert_eq!(l.task_calls(0), [mode_check("app")]);
}

#[test]
fn a_nudge_needs_the_main_transcript_on_the_childs_screen() {
    let l = Launcher::start();
    let view = l.status_file("app").with_file_name("view");

    l.stall("app");

    fs::write(&view, "agent").unwrap();
    assert_eq!(l.nudge("app"), nudge_refused("app", "agent view open"));

    for bad in ["", "main\n", "background"] {
        fs::write(&view, bad).unwrap();
        assert_eq!(
            l.nudge("app"),
            nudge_refused("app", "agent view unknown"),
            "{bad:?}"
        );
    }

    fs::remove_file(&view).unwrap();
    assert_eq!(l.nudge("app"), nudge_refused("app", "agent view unknown"));

    fs::write(l.file("main"), "main").unwrap();
    symlink(l.file("main"), &view).unwrap();
    assert_eq!(l.nudge("app"), nudge_refused("app", "agent view unknown"));

    // The agents screen leaves the file at the transcript that was open before it.
    fs::remove_file(&view).unwrap();
    fs::write(&view, "main").unwrap();
    fs::write(l.file("screen.app"), AGENTS_SCREEN).unwrap();
    assert_eq!(l.nudge("app"), nudge_refused("app", "agents screen open"));

    assert!(
        l.task_calls(0)
            .iter()
            .all(|call| *call == mode_check("app"))
    );
}

// The screen clock runs on the launcher's monotonic clock, so this test waits it out once.
#[test]
fn a_view_that_opens_during_a_nudge_stops_it() {
    let l = Launcher::spawn(&["projects/app", "projects/lib.rs", "projects/spare"]);
    let on = |call: &str, commands: String| {
        fs::write(l.file(&format!("on.{call}")), commands).unwrap();
    };
    let open_view = |session: &str| {
        let view = l.status_file(session).with_file_name("view");

        format!("printf agent > '{}'\n", view.display())
    };
    let sessions = ["app", "lib_rs", "spare"];

    for session in sessions {
        l.stall(session);
        assert_eq!(
            l.nudge(session),
            nudge_refused(session, "screen changed recently")
        );
    }
    thread::sleep(Duration::from_secs(21));

    // Before the paste: nothing is pasted, and the time of a paste is not taken.
    let screen = l.file("screen.app");
    let open_agents_screen = format!("printf '%s' '{AGENTS_SCREEN}' > '{}'\n", screen.display());
    let mut stopped = delivered("app", false)[..2].to_vec();

    stopped.extend(calls(&[&["delete-buffer", "-b", "claude-nudge"]]));

    for (commands, reason) in [
        (open_view("app"), "agent view open"),
        (open_agents_screen, "agents screen open"),
    ] {
        let seen = l.tmux_calls().len();

        on("set-buffer", commands);
        assert_eq!(l.nudge("app"), nudge_refused("app", reason));
        assert_eq!(l.task_calls(seen), stopped);
        fs::write(l.status_file("app").with_file_name("view"), "main").unwrap();
        fs::write(&screen, IDLE).unwrap();
    }

    let seen = l.tmux_calls().len();

    fs::remove_file(l.file("on.set-buffer")).unwrap();
    fs::write(l.file("pasted.app"), PASTED).unwrap();
    assert_eq!(l.nudge("app"), nudged("app"));
    assert_eq!(l.task_calls(seen), delivered("app", true));

    // Before Enter: the text is in the input, and an agent's transcript keeps it there.
    let seen = l.tmux_calls().len();

    fs::write(l.file("pasted.lib_rs"), PASTED).unwrap();
    on("paste-buffer", open_view("lib_rs"));
    assert_eq!(
        l.nudge("lib_rs"),
        nudge_refused("lib_rs", "agent view open")
    );
    assert_eq!(l.task_calls(seen), delivered("lib_rs", false));

    let seen = l.tmux_calls().len();

    fs::remove_file(l.file("on.paste-buffer")).unwrap();
    fs::write(l.file("pasted.spare"), AGENTS_SCREEN).unwrap();
    assert_eq!(
        l.nudge("spare"),
        nudge_refused("spare", "agents screen open")
    );
    assert_eq!(l.task_calls(seen), delivered("spare", false));
}

/// The tmux calls of one nudge of `session`, with Enter only for a paste that showed.
fn delivered(session: &str, enter: bool) -> Vec<Vec<String>> {
    let target = format!("%{session}");
    let mut expected = vec![
        mode_check(session),
        ["set-buffer", "-b", "claude-nudge", "continue"]
            .map(String::from)
            .to_vec(),
        [
            "paste-buffer",
            "-p",
            "-d",
            "-b",
            "claude-nudge",
            "-t",
            &target,
        ]
        .map(String::from)
        .to_vec(),
    ];

    if enter {
        expected.extend(calls(&[&["send-keys", "-t", &target, "Enter"]]));
    }

    expected
}

// The screen clock runs on the launcher's monotonic clock, so this test waits it out once.
#[test]
fn a_still_child_at_its_prompt_is_nudged_once_and_only_when_the_text_landed() {
    let l = Launcher::spawn(&["projects/app", "projects/lib.rs", "projects/spare"]);

    fs::write(
        l.fx.root.join(format!("{TASK}.state/used")),
        "app+api/brief-1.md\napp+big/brief-1.md\n",
    )
    .unwrap();
    for session in ["app", "app+api", "lib_rs", "spare", "app+big"] {
        l.stall(session);
        if session == "app+big" {
            fs::write(
                l.file("screen.app+big"),
                format!("{}{PASTED}", "x\n".repeat(32 * 1024)),
            )
            .unwrap();
        }
        assert_eq!(
            l.nudge(session),
            nudge_refused(session, "screen changed recently")
        );
    }
    thread::sleep(Duration::from_secs(21));

    // A capture that reaches the output cap is no look, so its screen clock never runs.
    let seen = l.tmux_calls().len();

    assert_eq!(
        l.nudge("app+big"),
        nudge_refused("app+big", "screen changed recently")
    );
    assert_eq!(l.task_calls(seen), [mode_check("app+big")]);

    for session in ["app", "app+api"] {
        let seen = l.tmux_calls().len();

        fs::write(l.file(&format!("pasted.{session}")), PASTED).unwrap();
        assert_eq!(
            l.task_launch(&json!({ "nudge": session }).to_string()),
            (0, nudged(session), String::new())
        );
        assert_eq!(l.task_calls(seen), delivered(session, true));
    }

    // The paste leaves the screen as it was, so no Enter follows, and other requests wait.
    let seen = l.tmux_calls().len();

    thread::scope(|s| {
        let no_match = s.spawn(|| l.nudge("lib_rs"));

        assert!(
            wait_until(|| l.task_calls(seen).len() >= 3, WAIT),
            "{:?}",
            l.log.lines()
        );
        assert_eq!(l.nudge("spare"), reply(&[], &[("", "busy")]));
        assert_eq!(l.status().len(), 5);
        assert_eq!(
            no_match.join().unwrap(),
            nudge_refused("lib_rs", "no idle prompt")
        );
    });
    assert_eq!(l.task_calls(seen), delivered("lib_rs", false));

    // A failed `set-buffer` pastes nothing, so it leaves no buffer and no time of a paste.
    let seen = l.tmux_calls().len();

    fs::write(l.file("fail.set-buffer"), "").unwrap();
    assert_eq!(l.nudge("spare"), nudge_refused("spare", "no idle prompt"));
    assert_eq!(l.task_calls(seen), delivered("spare", false)[..2]);
    fs::remove_file(l.file("fail.set-buffer")).unwrap();

    let seen = l.tmux_calls().len();

    fs::write(l.file("fail.paste-buffer"), "").unwrap();
    assert_eq!(l.nudge("spare"), nudge_refused("spare", "no idle prompt"));

    let mut expected = delivered("spare", false);

    expected.extend(calls(&[&["delete-buffer", "-b", "claude-nudge"]]));
    assert_eq!(l.task_calls(seen), expected);

    // The screens stood still, so only the time of the last paste refuses a second nudge.
    for session in ["lib_rs", "spare"] {
        let seen = l.tmux_calls().len();

        assert_eq!(l.nudge(session), nudge_refused(session, "nudged recently"));
        assert_eq!(l.task_calls(seen), [mode_check(session)]);
    }

    assert!(l.log.logged(&format!("{TASK} nudged session=\"app+api\"")));
    assert!(l.log.logged(&format!(
        "{TASK} refused session=\"lib_rs\" reason=\"no idle prompt\""
    )));
    assert!(l.log.lines().iter().all(|line| !line.contains("continue")));
}

#[test]
fn a_nudge_reaches_claude_while_the_pane_beside_it_is_active() {
    let fx = Fixture::new();
    let run = fx.run.join(TASK);

    install_executable(
        &fx.base.join("tmux"),
        &format!("#!{}\nexec tmux \"$@\"\n", bash().display()),
    );
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&run)
        .unwrap();

    let l = Launcher::serve(fx, &["projects/app", "projects/lib.rs"]);
    let bash = bash().display().to_string();
    let typed = |name: &str| l.file(&format!("typed.{name}"));
    // The terminal echoes a paste behind the marker, as Claude's input box shows it.
    let prompt = |name: &str| format!("printf '> '; exec cat >'{}'", typed(name).display());

    l.stall("app");
    l.stall("lib_rs");

    let server = Server::start(
        run.join("tmux.sock"),
        &["-s", "app", "--", &bash, "-c", &prompt("app")],
    );

    // This session is one from before the pane was marked.
    server.tmux(&[
        "new-session",
        "-d",
        "-s",
        "lib_rs",
        "--",
        &bash,
        "-c",
        &prompt("lib_rs"),
    ]);
    server.tmux(&[
        "set-option",
        "-F",
        "-t",
        "=app:",
        "@claude-pane",
        "#{pane_id}",
    ]);
    server.tmux(&[
        "split-window",
        "-t",
        "=app:",
        "--",
        &bash,
        "-c",
        &prompt("shell"),
    ]);

    for name in ["app", "lib_rs", "shell"] {
        assert!(wait_until(|| typed(name).exists(), WAIT), "{name}");
    }

    for session in ["app", "lib_rs"] {
        assert_eq!(
            l.nudge(session),
            nudge_refused(session, "screen changed recently")
        );
    }
    thread::sleep(Duration::from_secs(21));

    for session in ["app", "lib_rs"] {
        assert_eq!(l.nudge(session), nudged(session));
        assert!(
            wait_until(
                || fs::read_to_string(typed(session)).unwrap() == "continue\n",
                WAIT
            ),
            "{session}"
        );
    }

    assert_eq!(fs::read_to_string(typed("shell")).unwrap(), "");
}
