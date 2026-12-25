use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nix::fcntl::{Flock, FlockArg};

use crate::fixture::{GENERATED, Home, on_terminal, text, tmux_calls};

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
    let repo = fx.repo("projects/app");
    let run = fx.run.join("claude-task").join(GENERATED);

    fs::create_dir_all(fx.root().join(GENERATED)).unwrap();
    symlink(GENERATED, fx.root().join("alpha")).unwrap();
    fx.sessions(GENERATED, &[], &["app", "lib_rs"]);
    fs::create_dir_all(format!("{repo}/src")).unwrap();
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
                "S 41 $0 0 %1  0 {repo}/src\n\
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
  ??? Fix?[2J it
2 task alpha  working  attached
  Plan
  3 app  idle 2h  attached
    build
  4 lib_rs  working  detached
    S 9 $5 0   app /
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

fn picked(fx: &Home, words: &[&str], input: &str) -> (Option<i32>, String, Vec<Vec<String>>) {
    let mut command = fx.command("attach");

    command
        .arg(fx.file("config.json"))
        .args(words)
        .env("TMUX", "/run/claude-tmux/1.sock,1,0");
    let _ = fs::remove_file(fx.file("tmux-calls"));

    let (code, shown, _) = on_terminal(command, input);
    let attached = tmux_calls(&fx.short)
        .into_iter()
        .filter(|call| call.iter().any(|arg| arg == "attach"))
        .collect();

    (code, shown, attached)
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
            "task alpha\n  1 lib_rs  working  detached\n    S 9 $5 0   app /\n".into(),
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
        "claude-task: no running session matches \"none\\u001b\"\n"
    );
}

#[test]
fn a_session_from_before_the_marked_pane_is_listed_but_no_prompt_session() {
    let fx = Home::new();

    own_server(
        &fx,
        7,
        "S 7 $3 0   3 /\nS 7 $0 0   0 /srv/work\nP $3 %1 0 prompt\nP $0 %8 0 other\nP $0 %0 0 mine\n",
    );
    // Claude has ended here and only a prompt is left.
    own_server(&fx, 8, "S 8 $1 1   1 /\nP $1 %1 0 prompt\n");

    assert_eq!(listed(&fx, &[]).1, "1 work  running  detached\n  mine\n");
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

    assert_eq!(listed(&fx, &[]).1, LIST);
    assert!(
        start.elapsed() < Duration::from_secs(6),
        "{:?}",
        start.elapsed()
    );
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
        (locks.join("41.1.wait.lock"), "1 app  prompt  "),
        (locks.join("41.1.lock"), "1 app  prompt  "),
        (locks.join("42.0.wait.lock"), "2 task alpha  prompt  "),
        (run.join("app.prompt.lock"), "3 app  prompt  "),
        (locks.join("9.1.lock"), "4 lib_rs  prompt  "),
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
    ] {
        assert_eq!(
            picked(&fx, &[word], ""),
            (Some(0), String::new(), vec![call]),
            "{word}"
        );
        assert_eq!(fx.read("attach-tmux"), "unset\n");
    }
}

#[test]
fn a_task_lists_its_sessions_and_the_choice_returns_to_the_list() {
    let fx = Home::new();
    let [_, meta, children] = sessions(&fx);
    let list = "\
1 task alpha  working  attached
  Plan
  2 app  idle 2h  attached
    build
  3 lib_rs  working  detached
    S 9 $5 0   app /
";

    for word in ["alpha", GENERATED, "alp"] {
        let (code, shown, attached) = picked(&fx, &[word], "3\n1\n\n");

        assert_eq!(code, Some(0));
        assert_eq!(shown.matches(list).count(), 3, "{shown}");
        assert_eq!(attached, [attach(&children, "$1"), attach(&meta, "$0")]);
    }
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
