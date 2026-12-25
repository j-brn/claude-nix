use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nix::fcntl::{Flock, FlockArg};

use crate::attach_terminal::Terminal;
use crate::fixture::{GENERATED, Home, on_terminal, text, tmux_calls, wait_child};

/// Makes the fake server of the socket named after `pid` answer with `lines`.
fn own_server(fx: &Home, pid: u32, lines: &str) -> PathBuf {
    let dir = fx.run.join("claude-tmux");
    let socket = dir.join(format!("{pid}.sock"));

    fs::create_dir_all(&dir).unwrap();
    fs::write(&socket, "").unwrap();
    fs::write(dir.join(format!("{pid}.sock.sessions")), lines).unwrap();

    socket
}

/// An ordinary session in the project `app`, a meta session and two children of a named task.
fn sessions(fx: &Home) -> [PathBuf; 3] {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let old = now - 7300;
    let run = fx.run.join("claude-task").join(GENERATED);

    fs::create_dir_all(fx.root().join(GENERATED)).unwrap();
    symlink(GENERATED, fx.root().join("alpha")).unwrap();
    fx.sessions(GENERATED, &[], &["app", "lib_rs"]);
    fs::write(
        run.join("tmux.sock.sessions"),
        format!(
            "S 9 $0 1 %0  app /\nS 9 $1 0 %1  lib_rs /\nS 9 $2 0   2 /\n\
             P $0 %0 {old} build\nP $1 %1 {now} S 9 $5 0   app /\nP $2 %2 {now} prompt\n"
        ),
    )
    .unwrap();

    [
        // The panel or a shell beside Claude's pane counts for nothing.
        own_server(
            fx,
            41,
            &format!(
                "S 41 $0 0 %1  0 app\n\
                 P $0 %0 {now} shell\nP $0 %1 {old} \u{2733} Fix\u{1b}[2J it\n"
            ),
        ),
        own_server(
            fx,
            42,
            &format!("S 42 $0 1 %0 {GENERATED}  /\nP $0 %0 {now} Plan\n"),
        ),
        run.join("tmux.sock"),
    ]
}

const LIST: &str = "\
1 app  idle 2h  detached
» ??? Fix?[2J it
2 task alpha  working  attached
» Plan
  3 app  idle 2h  attached
»   build
  4 lib_rs  working  detached
»   S 9 $5 0   app /
";

fn listed(fx: &Home, words: &[&str]) -> (Option<i32>, String, String) {
    let output = fx
        .command("attach")
        .arg(fx.file("config.json"))
        .args(words)
        .output()
        .unwrap();

    (
        output.status.code(),
        text(&output.stdout).into(),
        text(&output.stderr).into(),
    )
}

fn attaches(fx: &Home) -> Vec<Vec<String>> {
    tmux_calls(&fx.short)
        .into_iter()
        .filter(|call| call.iter().any(|arg| arg == "attach"))
        .collect()
}

fn picked(fx: &Home, words: &[&str], input: &str) -> (Option<i32>, String, Vec<Vec<String>>) {
    let mut command = fx.command("attach");

    command
        .arg(fx.file("config.json"))
        .args(words)
        .env("TMUX", "/run/claude-tmux/1.sock,1,0");
    let _ = fs::remove_file(fx.file("tmux-calls"));

    let (code, shown, _) = on_terminal(command, input);

    (code, shown, attaches(fx))
}

fn attach(socket: &Path, id: &str) -> Vec<String> {
    ["-uN", "-S", socket.to_str().unwrap(), "attach", "-t", id]
        .map(String::from)
        .into()
}

#[test]
fn without_a_terminal_the_list_is_printed_once() {
    let fx = Home::new();

    assert_eq!(
        listed(&fx, &[]),
        (Some(0), "No session is running.\n".into(), String::new())
    );

    sessions(&fx);
    assert_eq!(listed(&fx, &[]), (Some(0), LIST.into(), String::new()));
    // One hit is not attached to either.
    assert_eq!(
        listed(&fx, &["lib"]),
        (
            Some(0),
            "task alpha\n  1 lib_rs  working  detached\n»   S 9 $5 0   app /\n".into(),
            String::new()
        )
    );
    assert!(
        !tmux_calls(&fx.short)
            .iter()
            .any(|call| call.contains(&"attach".to_owned()))
    );

    let (code, out, err) = listed(&fx, &["none\u{1b}"]);

    assert_eq!((code, out.as_str()), (Some(1), ""));
    assert_eq!(
        err,
        "claude-task: no running session and no job matches \"none\\u001b\"\n"
    );
}

#[test]
fn a_session_from_before_the_marked_pane_is_listed_but_no_prompt_session() {
    let fx = Home::new();

    own_server(
        &fx,
        7,
        "S 7 $3 0   3 /\nS 7 $0 0   0 work\nP $3 %1 0 prompt\nP $0 %8 0 other\nP $0 %0 0 mine\n",
    );
    // Claude has ended here and only a prompt is left.
    own_server(&fx, 8, "S 8 $1 1   1 /\nP $1 %1 0 prompt\n");

    assert_eq!(listed(&fx, &[]).1, "1 work  idle  detached\n» mine\n");
    assert_eq!(
        picked(&fx, &["7"], "").2,
        [attach(&fx.run.join("claude-tmux/7.sock"), "$0")]
    );
}

#[test]
fn servers_that_are_gone_or_hang_hide_no_session_and_cost_one_timeout() {
    let fx = Home::new();

    sessions(&fx);

    for (pid, kind) in [(1, "gone"), (2, "hang"), (3, "hang"), (4, "hang")] {
        let socket = own_server(&fx, pid, "");

        fs::write(format!("{}.{kind}", socket.display()), "").unwrap();
    }
    fx.server("beta", "hang");
    fs::write(fx.run.join("claude-tmux/5.args"), "").unwrap();

    let start = Instant::now();

    assert_eq!(
        listed(&fx, &[]).1,
        format!("{LIST}No answer from pid 2, pid 3, pid 4, task beta.\n")
    );
    assert!(
        start.elapsed() < Duration::from_secs(6),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(
        listed(&fx, &["2"]),
        (
            Some(1),
            "No answer from pid 2, pid 3, pid 4, task beta.\n".into(),
            "claude-task: no running session and no job matches \"2\"\n".into()
        )
    );
}

#[test]
fn a_session_whose_client_is_on_a_prompt_is_attached() {
    let fx = Home::new();

    own_server(
        &fx,
        7,
        "S 7 $0 0 %0  0 work\nS 7 $3 1   3 work\nP $0 %0 0 mine\nP $3 %1 0 prompt\n",
    );

    assert_eq!(listed(&fx, &[]).1, "1 work  idle  attached\n» mine\n");
}

#[test]
fn a_held_lock_shows_a_prompt_and_the_list_creates_no_lock() {
    let fx = Home::new();

    sessions(&fx);
    listed(&fx, &[]);

    let locks = fx.run.join("claude-prompt");
    let run = fx.run.join("claude-task").join(GENERATED);

    assert!(!locks.exists());
    assert!(!run.join("app.prompt.lock").exists());
    fs::create_dir(&locks).unwrap();

    for (path, row) in [
        (locks.join("41.1.wait.lock"), "1 app  prompt  detached"),
        (locks.join("41.1.lock"), "1 app  prompt  "),
        (locks.join("42.0.wait.lock"), "2 task alpha  prompt  "),
        (run.join("app.prompt.lock"), "3 app  prompt  "),
        (locks.join("9.1.wait.lock"), "4 lib_rs  prompt  detached"),
        // The client is on the session of the prompt.
        (locks.join("9.1.lock"), "4 lib_rs  prompt  attached"),
    ] {
        let lock = Flock::lock(
            File::create(&path).unwrap(),
            FlockArg::LockExclusiveNonblock,
        )
        .unwrap();
        let held = listed(&fx, &[]).1;

        assert!(held.contains(row), "{path:?}: {held}");
        assert_eq!(held.matches("  prompt  ").count(), 1, "{path:?}: {held}");
        drop(lock);
        assert_eq!(listed(&fx, &[]).1, LIST, "{path:?}");
    }
}

#[test]
fn a_word_that_names_one_session_attaches_to_it() {
    let fx = Home::new();
    let [own, meta, children] = sessions(&fx);

    for (word, call) in [
        ("41", attach(&own, "$0")),
        ("42", attach(&meta, "$0")),
        ("lib", attach(&children, "$1")),
        ("lib.rs", attach(&children, "$1")),
    ] {
        assert_eq!(
            picked(&fx, &[word], ""),
            (Some(0), String::new(), vec![call]),
            "{word}"
        );
        assert_eq!(fx.read("attach-tmux"), "unset\n");
    }

    fs::write(fx.file("attach-fail"), "").unwrap();
    assert_eq!(picked(&fx, &["41"], "").0, Some(3));
}

#[test]
fn a_task_lists_its_sessions_and_the_choice_returns_to_the_list() {
    let fx = Home::new();
    let [_, meta, children] = sessions(&fx);
    let list = "\
1 task alpha  working  attached
» Plan
  2 app  idle 2h  attached
»   build
  3 lib_rs  working  detached
»   S 9 $5 0   app /
";

    for word in ["alpha", GENERATED, "alp"] {
        let _ = fs::remove_file(fx.file("tmux-calls"));
        let mut terminal = Terminal::attach(&fx, word);

        // What is typed before the session is left is no choice.
        for (count, keys) in [(1, "3\n2\n"), (2, "1\n"), (3, "\n")] {
            let shown = terminal.asked(count);

            assert!(shown.contains(list), "{shown}");
            terminal.press(keys.as_bytes());
        }

        assert!(wait_child(&mut terminal.script).success());
        assert_eq!(
            attaches(&fx),
            [attach(&children, "$1"), attach(&meta, "$0")]
        );
    }
}

#[test]
fn only_the_chosen_server_is_asked_before_the_attach() {
    let fx = Home::new();
    let [own, ..] = sessions(&fx);
    let mut terminal = Terminal::attach(&fx, "");

    terminal.asked(1);
    fs::remove_file(fx.file("tmux-calls")).unwrap();
    terminal.press(b"1\n");
    terminal.asked(2);

    // The format of the listing holds a line break, which splits its call in the log.
    let calls: Vec<_> = tmux_calls(&fx.short)
        .into_iter()
        .filter(|call| call[0] == "-uN")
        .collect();

    assert_eq!(
        (calls[0][..4].join(" "), &calls[1]),
        (
            format!("-uN -S {} list-sessions", own.display()),
            &attach(&own, "$0")
        )
    );
    terminal.press(b"q\n");
    assert!(wait_child(&mut terminal.script).success());
}

#[test]
fn the_list_ends_with_q_an_empty_line_or_the_end_of_the_input() {
    let fx = Home::new();

    sessions(&fx);

    // 4 is the end of transmission character.
    for input in ["q\n", "\n", "\u{4}"] {
        let (code, shown, attached) = picked(&fx, &[], input);

        assert_eq!(code, Some(0), "{input:?}");
        assert_eq!(shown.matches(LIST).count(), 1, "{input:?}: {shown}");
        assert!(attached.is_empty());
    }

    let (code, shown, attached) = picked(&fx, &[], "0\n5\nx\n-1\nq\n");

    assert_eq!(code, Some(0));
    assert_eq!(shown.matches(LIST).count(), 5, "{shown}");
    assert_eq!(
        shown.matches("That is no number in the list.").count(),
        4,
        "{shown}"
    );
    assert!(attached.is_empty());
}
