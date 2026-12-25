use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::{fs, thread};

use nix::fcntl::{Flock, FlockArg};
use test_support::wait_until;

use crate::fixture::{
    FINGERPRINT, Filter, IDENTITIES_ANSWER, PROMPT_TIMEOUT, PUBLICKEY, SIGN_RESPONSE, UNIT, asks,
    git_login, git_signature, in_terminal, login, prompt, sign, string,
};

// One prompt at a time holds per filter process, so a confirm and an auto
// filter each hold one open.
#[test]
fn second_request_during_open_prompt_refused() {
    let confirm = Filter::start("confirm");
    let auto = Filter::start("auto");
    let refused = format!("{UNIT} sshsig git {FINGERPRINT} refused");

    confirm.zenity.hold_prompt();
    auto.zenity.hold_prompt();
    thread::scope(|s| {
        let first = s.spawn(|| confirm.request(&git_signature()));

        assert!(confirm.zenity.entered());
        assert_eq!(confirm.request(&git_signature()), 5);
        assert_eq!(confirm.request(&sign(&git_login(), b"")), 5);
        assert_eq!(confirm.request(&[11]), IDENTITIES_ANSWER);

        let login = s.spawn(|| auto.request(&sign(&git_login(), b"")));

        assert!(auto.zenity.entered());
        assert_eq!(auto.request(&sign(&git_login(), b"")), 5);
        assert_eq!(auto.request(&git_signature()), SIGN_RESPONSE);
        confirm.zenity.set("release", "");
        auto.zenity.set("release", "");
        assert_eq!(first.join().unwrap(), SIGN_RESPONSE);
        assert_eq!(login.join().unwrap(), SIGN_RESPONSE);
    });
    assert!(confirm.log.logged(&refused));
    assert_eq!(
        confirm
            .log
            .lines()
            .iter()
            .filter(|l| **l == refused)
            .count(),
        1
    );
}

#[test]
fn no_display_denies() {
    let f = Filter::spawn("confirm", "/repo", None, |command, _, _| {
        command.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
    });

    f.assert_refused(&git_signature());
    assert!(
        f.log
            .last_log(&format!("{UNIT} sshsig git {FINGERPRINT} denied"))
    );
    assert!(f.zenity.prompts().is_empty());
}

#[test]
fn prompt_passes_the_timeout_to_zenity() {
    let f = Filter::start("confirm");

    f.zenity
        .set("hook", "printf '%s\\n' \"$@\" > \"${0%/*}/argv\"\n");
    f.assert_passes(&git_signature());

    let argv = fs::read_to_string(f.zenity.path().with_file_name("argv")).unwrap();

    assert!(
        argv.lines()
            .any(|arg| arg == format!("--timeout={PROMPT_TIMEOUT}")),
        "{argv}"
    );
}

#[test]
fn markup_and_control_chars_cleaned() {
    let f = Filter::start("auto");
    let hostile = [&b"<b>root</b>&\x1b[31m\n\r\t\x00\xff"[..], &[b'A'; 100]].concat();

    f.assert_refused(&sign(&login(&hostile, PUBLICKEY, b""), b""));
    assert!(f.log.last_log(&format!(
        r"{UNIT} login \x3cb\x3eroot\x3c\x2fb\x3e\x26\x1b\x5b31m\x0a\x0d\x09\x00\xff{} {FINGERPRINT} refused",
        "A".repeat(42)
    )));
    f.assert_refused(&sign(&login(b"\x07ok\x7f", PUBLICKEY, b""), b""));
    assert!(
        f.log
            .last_log(&format!(r"{UNIT} login \x07ok\x7f {FINGERPRINT} refused"))
    );
    f.assert_refused(&sign(&login(b"x SHA256:abc allowed", PUBLICKEY, b""), b""));
    assert!(f.log.last_log(&format!(
        r"{UNIT} login x\x20SHA256\x3aabc\x20allowed {FINGERPRINT} refused"
    )));
}

#[test]
fn git_root_cannot_start_a_line_of_the_prompt() {
    let f = Filter::spawn("confirm", "/re\npo <b>&\t\u{e9}  x", None, |_, _, _| {});

    f.assert_passes(&git_signature());
    assert_eq!(
        f.zenity.prompts(),
        [
            "Claude jail claude-jail-test in /re?po ?b????? x asks to use SSH key\n\
             SHA256:kmYcvdi2GkPeWxB6XLjrZB8JHsy2Hm8luHMFp9GMvqk for a git signature.\n\
             Written by the session, not checked; only <bracketed> text is the host's:\n\
             <reason> <none stated: decide from the command lines below>\n\
             <command> <none found in the jail>"
        ]
    );
}

// A login prompt offers no extra button, so its question carries an empty label.
#[test]
fn terminal_prompt_allows_and_denies_a_login() {
    let f = Filter::start_in_terminal("confirm");
    let login = sign(&git_login(), b"");

    for reply in ["allow", "deny"] {
        let question = thread::scope(|s| {
            let asked = s.spawn(|| f.tmux.answer(reply));

            if reply == "allow" {
                f.assert_passes(&login);
            } else {
                f.assert_refused(&login);
            }

            asked.join().unwrap()
        });

        assert_eq!(question[0], "ask");
        assert_eq!(question[3], "");
        assert_eq!(
            question[4],
            prompt(&[
                asks(),
                format!("{FINGERPRINT} to log in as user git"),
                "on an unknown host; this login does not name the host.".to_string(),
            ])
        );
    }

    assert!(f.zenity.prompts().is_empty());
    assert!(
        f.log
            .last_log(&format!("{UNIT} login git {FINGERPRINT} denied"))
    );
}

#[test]
fn terminal_extra_button_opens_the_window() {
    let f = Filter::start_in_terminal("confirm");
    let question = thread::scope(|s| {
        let asked = s.spawn(|| f.tmux.answer("extra"));

        f.assert_passes(&git_signature());

        asked.join().unwrap()
    });

    assert_eq!(question[3], "Allow for 30 min");
    assert_eq!(
        question[4],
        prompt(&[asks(), format!("{FINGERPRINT} for a git signature.")])
    );
    assert!(
        f.log
            .last_log(&format!("{UNIT} sshsig git {FINGERPRINT} window-opened"))
    );
    f.assert_passes(&git_signature());
    assert!(f.zenity.prompts().is_empty());
    assert_eq!(
        f.tmux
            .calls()
            .iter()
            .filter(|call| call[..2] == ["-N", "new-session"])
            .count(),
        1
    );
}

#[test]
fn terminal_prompt_of_a_child_without_a_client_shows_on_the_displayed_pane() {
    let f = Filter::spawn("confirm", "/repo", None, |command, tmux, runtime| {
        let display = runtime.join("display");

        fs::write(&display, "/tmux/meta,2,0\n%4\n").unwrap();
        fs::set_permissions(&display, fs::Permissions::from_mode(0o600)).unwrap();
        tmux.set("list-clients", "", 0);
        tmux.set("socket.list-clients", "1 1 5 $0 /dev/pts/5\n", 0);
        tmux.set("socket.display-message", "2 %4\n", 0);
        in_terminal(command, tmux, runtime);
        command
            .env("CLAUDE_PROMPT_DISPLAY", &display)
            .env("CLAUDE_PROMPT_ORIGIN", "app");
    });

    for request in [git_signature(), sign(&git_login(), b"")] {
        let question = thread::scope(|s| {
            let asked = s.spawn(|| f.tmux.answer("allow"));

            f.assert_passes(&request);

            asked.join().unwrap()
        });

        assert_eq!(question[2], "app");
    }

    let calls: Vec<String> = f.tmux.calls().iter().map(|call| call.join(" ")).collect();

    assert_eq!(
        calls
            .iter()
            .filter(|call| call.starts_with("-S /tmux/meta -N new-session"))
            .count(),
        2,
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|call| call == "capture-pane -p -t %3 -S -500"),
        "{calls:?}"
    );
    assert!(f.zenity.prompts().is_empty());
}

#[test]
fn terminal_drops_a_queued_signature_whose_client_left() {
    let f = Filter::start_in_terminal("confirm");
    let dir = f.sock.with_file_name("claude-prompt");

    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();

    let _held = Flock::lock(
        fs::File::create(dir.join("1.3.lock")).unwrap(),
        FlockArg::LockExclusiveNonblock,
    )
    .unwrap();
    let mut conn = UnixStream::connect(&f.sock).unwrap();

    conn.write_all(&string(&git_signature())).unwrap();
    // The request has to reach the queue before the client leaves.
    assert!(wait_until(|| !f.tmux.calls().is_empty(), 10));
    // A concurrent spawn may still hold a copy of the fd between fork and exec.
    conn.shutdown(std::net::Shutdown::Both).unwrap();
    drop(conn);

    assert!(
        f.log
            .logged(&format!("{UNIT} sshsig git {FINGERPRINT} refused"))
    );
    assert!(
        !f.tmux
            .calls()
            .iter()
            .any(|call| call.contains(&"new-session".to_string()))
    );
    assert!(f.zenity.prompts().is_empty());
    assert!(f.take_seen().is_empty());
}

#[test]
fn a_signature_nobody_is_attached_for_fails_and_the_journal_says_why() {
    let f = Filter::start_in_terminal("confirm");

    f.tmux.set("list-clients", "", 0);

    // Half-closed, as the other requests are, it would read as a client that left.
    let mut conn = UnixStream::connect(&f.sock).unwrap();
    let mut reply = [0; 5];

    conn.write_all(&string(&git_signature())).unwrap();
    conn.read_exact(&mut reply).unwrap();
    assert_eq!(reply, [0, 0, 0, 1, 5]);
    assert!(
        f.log
            .last_log(&format!("{UNIT} sshsig git {FINGERPRINT} no-terminal"))
    );
    assert!(f.zenity.prompts().is_empty());
    assert!(f.take_seen().is_empty());
}
