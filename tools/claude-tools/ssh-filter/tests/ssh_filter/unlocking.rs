use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use std::{fs, thread};

use nix::sys::socket::{MsgFlags, recv};
use test_support::{WAIT, wait_until};

use crate::fixture::{
    Filter, PHRASE, SIGN_RESPONSE, UNIT, git_login, git_signature, in_terminal, listing,
    read_reply, sign, string, with_phrase, with_push_grant,
};

const TRIED: &str = "stdin 0 0";

fn prompt_dir(f: &Filter) -> PathBuf {
    f.sock.with_file_name("claude-prompt")
}

fn stamp(f: &Filter) -> PathBuf {
    prompt_dir(f).join("unlocked")
}

fn marker(f: &Filter) -> PathBuf {
    prompt_dir(f).join(format!("{UNIT}.unlock-denied"))
}

fn write_marker(f: &Filter) {
    let dir = prompt_dir(f);

    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(marker(f), "none").unwrap();
}

fn close(conn: UnixStream) {
    // A concurrent spawn may still hold a copy of the fd between fork and exec.
    conn.shutdown(Shutdown::Both).unwrap();
}

// A listing whose client leaves once its screen is up.
fn leave_screen(f: &Filter) {
    let showings = f.tmux.showings();
    let conn = f.send_listing();

    assert!(wait_until(|| f.tmux.showings() > showings, WAIT));

    let (mut screen, _) = f.tmux.question();

    close(conn);
    request_ended(&mut screen);
}

fn is_answered(conn: &UnixStream, within: Duration) -> bool {
    conn.set_read_timeout(Some(within)).unwrap();

    let answered = recv(conn.as_raw_fd(), &mut [0; 1], MsgFlags::MSG_PEEK).is_ok();

    conn.set_read_timeout(None).unwrap();

    answered
}

// The helper closes its side once the request has ended, and keeps the client until the prompt
// program closes the other.
fn request_ended(screen: &mut UnixStream) {
    assert_eq!(screen.read(&mut [0; 1]).unwrap(), 0);
}

// The seconds a question was given. Up to 1.5 s of its time pass before it shows after another one.
fn seconds(question: &[String]) -> u64 {
    question[1].parse().unwrap()
}

fn ask_signature(f: &Filter, conn: &mut UnixStream) -> Vec<String> {
    let question = thread::scope(|s| {
        let asked = s.spawn(|| {
            let showings = f.tmux.showings();

            conn.write_all(&string(&git_signature())).unwrap();
            assert!(wait_until(|| f.tmux.showings() > showings, WAIT));
            f.tmux.answer("allow")
        });

        asked.join().unwrap()
    });

    assert_eq!(read_reply(conn)[0], SIGN_RESPONSE);

    question
}

#[test]
fn locked_agent_answers_at_once_and_starts_no_unlock_under_a_push_grant() {
    for screen in [false, true] {
        let mut file = None;
        let f = Filter::spawn("confirm", "/repo", Some("45"), |command, tmux, sockets| {
            if screen {
                with_phrase(command, tmux, sockets);
            }

            file = Some(with_push_grant(command, sockets));
        });

        f.set_keys(&[0]);
        fs::write(file.unwrap(), "1 away\n").unwrap();

        let mut conn = f.send_listing();

        assert!(is_answered(&conn, Duration::from_secs(5)));
        assert_eq!(read_reply(&mut conn), listing(0));
        conn.write_all(&string(&sign(&git_login(), b""))).unwrap();
        assert!(is_answered(&conn, Duration::from_secs(5)));
        assert_eq!(read_reply(&mut conn), [5]);
        // Long enough for a program or a screen that the listing started to show.
        thread::sleep(Duration::from_secs(1));
        assert!(f.launches().is_empty());
        assert_eq!(f.tmux.showings(), 0);
        assert!(f.zenity.prompts().is_empty());
    }
}

#[test]
fn push_grant_ends_a_running_wait_before_its_screen_opens() {
    for screen in [false, true] {
        let mut file = None;
        let f = Filter::spawn("confirm", "/repo", Some("45"), |command, tmux, sockets| {
            if screen {
                with_phrase(command, tmux, sockets);
            }

            file = Some(with_push_grant(command, sockets));
        });
        let grant = || fs::write(file.as_ref().unwrap(), "1 away\n").unwrap();
        let mut conn = if screen {
            list_during_a_question(&f, grant)
        } else {
            f.set_keys(&[0]);

            let conn = f.send_listing();

            assert!(wait_until(|| f.launches() == ["0"], WAIT));
            grant();

            conn
        };

        assert!(is_answered(&conn, Duration::from_secs(5)));
        assert_eq!(read_reply(&mut conn), listing(0));
        // Long enough for the next try of a screen.
        thread::sleep(Duration::from_millis(1500));
        assert_eq!(f.tmux.showings(), usize::from(screen));
        assert_eq!(f.launches().len(), 1);
    }
}

#[test]
fn push_grant_takes_down_the_screen_of_a_running_wait() {
    let mut file = None;
    let f = Filter::spawn("confirm", "/repo", Some("45"), |command, tmux, sockets| {
        with_phrase(command, tmux, sockets);
        file = Some(with_push_grant(command, sockets));
    });

    f.set_keys(&[0]);

    let mut conn = f.send_listing();
    let (mut screen, _) = f.tmux.question();

    fs::write(file.unwrap(), "1 away\n").unwrap();
    request_ended(&mut screen);
    assert!(is_answered(&conn, Duration::from_secs(5)));
    assert_eq!(read_reply(&mut conn), listing(0));
}

#[test]
fn open_vault_gives_its_keys_without_a_screen() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);
    f.set_unlock_status("0");

    let mut conn = f.send_listing();

    assert!(wait_until(|| f.launches() == [TRIED], 5));
    f.set_keys(&[1]);
    assert_eq!(read_reply(&mut conn), listing(1));
    assert_eq!(f.launches(), [TRIED]);
    assert_eq!(f.tmux.showings(), 0);
    assert!(stamp(&f).exists());
}

#[test]
fn screen_asks_for_the_first_caller_and_the_signature_gets_the_time_left() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);

    let started = Instant::now();
    let mut conn = f.send_listing();
    let (mut screen, question) = f.tmux.question();

    assert_eq!(question[0], "unlock");
    assert_eq!(question[2], "Vault locked");
    assert!(
        question[4].starts_with(&format!(
            "Claude jail {UNIT} in /repo asks for the SSH keys.\n"
        )),
        "{}",
        question[4]
    );
    assert_eq!(question[7], PHRASE);

    let mut second = f.send_listing();

    thread::sleep(Duration::from_secs(5));
    f.set_keys(&[1]);
    screen.write_all(b"unlocked\n").unwrap();
    drop(screen);
    assert_eq!(read_reply(&mut conn), listing(1));
    assert_eq!(read_reply(&mut second), listing(1));

    let spent = started.elapsed().as_secs();
    let left = seconds(&ask_signature(&f, &mut conn));
    let most = 45 - spent + 1;

    assert!((16..=most).contains(&left), "{left} after {spent}");

    let mut other = UnixStream::connect(&f.sock).unwrap();

    let full = seconds(&ask_signature(&f, &mut other));

    assert!((41..=45).contains(&full), "{full}");
    assert_eq!(f.launches(), [TRIED]);
    assert_eq!(f.tmux.showings(), 3);
    assert!(f.zenity.prompts().is_empty());

    let calls = f.tmux.calls().concat().join(" ");

    assert!(
        !question[4].contains(PHRASE)
            && !calls.contains(PHRASE)
            && !f.log.lines().concat().contains(PHRASE)
    );
}

#[test]
fn signature_after_a_long_wait_still_has_fifteen_seconds_on_screen() {
    let f = Filter::start_with_screen("10");

    f.set_keys(&[0]);

    let mut conn = f.send_listing();

    f.tmux.answer("unlocked");
    f.set_keys(&[1]);
    assert_eq!(read_reply(&mut conn), listing(1));

    let left = seconds(&ask_signature(&f, &mut conn));

    assert!((13..=17).contains(&left), "{left}");
}

#[test]
fn deny_silences_the_session_until_an_unlock_is_seen() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);

    let started = Instant::now();
    let mut conn = f.send_listing();
    let mut second = f.send_listing();

    f.tmux.answer("deny");
    assert_eq!(read_reply(&mut conn), listing(0));
    assert_eq!(read_reply(&mut second), listing(0));
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(marker(&f).exists());
    assert!(f.log.logged(&format!("{UNIT} unlock - - denied")));

    assert!(is_answered(&f.send_listing(), Duration::from_secs(1)));
    assert_eq!(f.launches(), [TRIED]);
    assert_eq!(f.tmux.showings(), 1);

    fs::write(stamp(&f), "\n").unwrap();

    let _conn = f.send_listing();

    assert!(wait_until(|| f.tmux.showings() == 2, WAIT));
}

#[test]
fn keys_that_appear_in_a_silent_session_end_the_silence() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);

    let mut conn = f.send_listing();

    f.tmux.answer("deny");
    assert_eq!(read_reply(&mut conn), listing(0));
    assert!(!stamp(&f).exists());
    f.set_keys(&[1]);
    assert_eq!(read_reply(&mut f.send_listing()), listing(1));
    assert!(stamp(&f).exists());
    f.set_keys(&[0]);

    let _conn = f.send_listing();

    assert!(wait_until(|| f.tmux.showings() == 2, WAIT));
}

#[test]
fn deny_on_another_screen_of_the_session_ends_the_wait() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);

    let mut conn = f.send_listing();
    let (mut screen, _) = f.tmux.question();

    fs::write(marker(&f), "none").unwrap();
    request_ended(&mut screen);
    drop(screen);
    assert_eq!(read_reply(&mut conn), listing(0));
    assert_eq!(f.tmux.showings(), 1);
}

#[test]
fn timeout_answers_while_the_screen_is_still_up_and_is_no_deny() {
    let f = Filter::start_with_screen("4");

    f.set_keys(&[0]);

    let mut conn = f.send_listing();
    let (mut screen, _) = f.tmux.question();

    assert_eq!(read_reply(&mut conn), listing(0));
    assert!(f.log.logged(&format!("{UNIT} unlock - - deadline")));
    request_ended(&mut screen);

    // The agent has keys again, but a question now would meet the screen that is still up.
    f.set_keys(&[1]);

    let mut held = f.send_listing();

    assert!(!is_answered(&held, Duration::from_millis(1500)));
    screen.write_all(b"expired\n").unwrap();
    drop(screen);
    assert_eq!(read_reply(&mut held), listing(1));
    assert!(!marker(&f).exists());
}

#[test]
fn listing_during_the_screen_waits_even_when_the_agent_holds_keys() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);

    let mut first = f.send_listing();
    let (mut screen, _) = f.tmux.question();

    f.set_keys(&[1]);

    let mut late = f.send_listing();

    request_ended(&mut screen);
    assert!(!is_answered(&late, Duration::from_millis(2500)));
    assert!(!is_answered(&first, Duration::from_millis(10)));
    drop(screen);
    assert_eq!(read_reply(&mut late), listing(1));
    assert_eq!(read_reply(&mut first), listing(1));
    ask_signature(&f, &mut late);
}

#[test]
fn success_without_keys_ends_the_wait_with_the_empty_listing() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);

    let started = Instant::now();
    let mut conn = f.send_listing();

    f.tmux.answer("unlocked");
    assert_eq!(read_reply(&mut conn), listing(0));
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(stamp(&f).exists());
    assert!(!marker(&f).exists());

    f.set_unlock_status("0");
    assert_eq!(read_reply(&mut f.send_listing()), listing(0));
    assert_eq!(f.launches(), [TRIED, TRIED]);
    assert_eq!(f.tmux.showings(), 1);
}

#[test]
fn next_wait_gets_its_screen_once_the_one_its_callers_left_is_gone() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);

    let left = f.send_listing();
    let (mut screen, _) = f.tmux.question();

    close(left);
    request_ended(&mut screen);

    let mut next = f.send_listing();

    assert!(wait_until(|| f.launches() == [TRIED, TRIED], 5));
    thread::sleep(Duration::from_millis(2500));
    assert_eq!(f.tmux.showings(), 1);
    drop(screen);
    assert!(wait_until(|| f.tmux.showings() == 2, WAIT));
    f.tmux.answer("unlocked");
    f.set_keys(&[1]);
    assert_eq!(read_reply(&mut next), listing(1));
}

#[test]
fn screen_that_broke_off_comes_again_only_for_a_new_wait() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);

    let conn = f.send_listing();

    drop(f.tmux.question());
    assert!(!is_answered(&conn, Duration::from_secs(3)));
    assert_eq!(f.tmux.showings(), 1);
    assert!(!marker(&f).exists());
    close(conn);
    thread::sleep(Duration::from_millis(2500));

    let _next = f.send_listing();

    assert!(wait_until(|| f.tmux.showings() == 2, WAIT));
}

#[test]
fn screen_comes_after_another_question_of_the_session() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);

    let mut signer = UnixStream::connect(&f.sock).unwrap();

    signer.write_all(&string(&git_signature())).unwrap();

    let (mut question, fields) = f.tmux.question();

    assert_eq!(fields[0], "ask");

    let _conn = f.send_listing();

    assert!(wait_until(|| f.launches() == [TRIED], 5));
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(f.tmux.showings(), 1);
    question.write_all(b"allow\n").unwrap();
    drop(question);
    assert_eq!(read_reply(&mut signer)[0], SIGN_RESPONSE);
    assert!(wait_until(|| f.tmux.showings() == 2, WAIT));
    assert_eq!(f.tmux.question().1[0], "unlock");
}

#[test]
fn tmux_that_fails_starts_the_unlock_program_as_without_a_phrase() {
    let f = Filter::start_with_screen("45");

    f.tmux.set("new-session", "", 1);
    f.set_keys(&[0]);

    let mut conn = f.send_listing();

    assert!(wait_until(|| f.launches() == [TRIED, "0"], WAIT));
    assert!(f.launch_env().contains(&"DISPLAY=:test".to_string()));
    f.set_keys(&[1]);
    assert_eq!(read_reply(&mut conn), listing(1));
    assert!(f.zenity.prompts().is_empty());
}

#[test]
fn deny_since_the_agent_was_seen_empty_outlasts_keys_that_may_be_older() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);
    leave_screen(&f);
    f.set_keys(&[1]);
    write_marker(&f);

    assert_eq!(read_reply(&mut f.send_listing()), listing(1));
    assert!(!stamp(&f).exists());
    f.set_keys(&[0]);
    assert!(is_answered(&f.send_listing(), Duration::from_secs(1)));
    assert_eq!(f.tmux.showings(), 1);
}

#[test]
fn silent_session_stays_quiet_when_its_phrase_becomes_unusable() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);
    write_marker(&f);
    fs::remove_file(f.sock.with_file_name("phrase")).unwrap();

    assert!(is_answered(&f.send_listing(), Duration::from_secs(1)));
    assert!(f.launches().is_empty());
}

#[test]
fn deny_that_cannot_be_recorded_still_ends_the_screens() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);

    let mut conn = f.send_listing();
    let (mut screen, _) = f.tmux.question();

    fs::create_dir(marker(&f)).unwrap();
    screen.write_all(b"deny\n").unwrap();
    drop(screen);
    assert_eq!(read_reply(&mut conn), listing(0));
    assert!(is_answered(&f.send_listing(), Duration::from_secs(1)));
    assert_eq!(f.launches(), [TRIED]);
    assert_eq!(f.tmux.showings(), 1);
}

#[test]
fn deny_that_cannot_be_recorded_counts_after_its_callers_left() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);

    let conn = f.send_listing();
    let (mut screen, _) = f.tmux.question();

    fs::create_dir(marker(&f)).unwrap();
    close(conn);
    request_ended(&mut screen);
    screen.write_all(b"deny\n").unwrap();
    drop(screen);
    assert!(wait_until(
        || f.log.logged(&format!("{UNIT} unlock - - denied")),
        WAIT
    ));
    assert!(is_answered(&f.send_listing(), Duration::from_secs(1)));
    assert_eq!(f.tmux.showings(), 1);
}

#[test]
fn program_that_outlives_its_screen_answers_the_wait_and_holds_the_next_screen() {
    let f = Filter::start_with_screen("120");

    f.set_keys(&[0]);

    let mut conn = f.send_listing();

    f.tmux.answer("started");
    assert!(!is_answered(&conn, Duration::from_secs(3)));
    assert_eq!(f.tmux.showings(), 1);
    f.set_keys(&[1]);
    assert_eq!(read_reply(&mut conn), listing(1));
    f.set_keys(&[0]);

    let next = f.send_listing();

    assert!(wait_until(|| f.launches() == [TRIED, TRIED], 5));
    assert!(!is_answered(&next, Duration::from_secs(4)));
    assert_eq!(f.tmux.showings(), 1);
}

#[test]
fn session_that_leaves_its_screens_gets_no_third_one_at_once() {
    let f = Filter::start_with_screen("120");

    f.set_keys(&[0]);
    leave_screen(&f);
    leave_screen(&f);

    let mut conn = f.send_listing();

    assert!(wait_until(|| f.launches() == [TRIED; 3], 5));
    assert!(!is_answered(&conn, Duration::from_secs(4)));
    assert_eq!(f.tmux.showings(), 2);
    f.set_keys(&[1]);
    assert_eq!(read_reply(&mut conn), listing(1));
}

#[test]
fn held_listing_is_answered_at_its_deadline_while_the_screen_stays() {
    let f = Filter::start_with_screen("4");

    f.set_keys(&[0]);

    let mut conn = f.send_listing();
    let (mut screen, _) = f.tmux.question();

    assert_eq!(read_reply(&mut conn), listing(0));
    request_ended(&mut screen);
    f.set_keys(&[1]);

    let started = Instant::now();

    assert_eq!(read_reply(&mut f.send_listing()), listing(1));
    assert!(started.elapsed() >= Duration::from_secs(4));
    drop(screen);
}

// A listing that waits while a signature is asked for; `meanwhile` runs before that is answered.
fn list_during_a_question(f: &Filter, meanwhile: impl FnOnce()) -> UnixStream {
    let mut signer = UnixStream::connect(&f.sock).unwrap();

    f.set_keys(&[0]);
    signer.write_all(&string(&git_signature())).unwrap();

    let (mut question, _) = f.tmux.question();
    let conn = f.send_listing();

    assert!(wait_until(|| f.launches() == [TRIED], 5));
    meanwhile();
    question.write_all(b"allow\n").unwrap();
    drop(question);
    assert_eq!(read_reply(&mut signer)[0], SIGN_RESPONSE);

    conn
}

#[test]
fn no_screen_starts_shortly_before_the_deadline() {
    let f = Filter::start_with_screen("8");
    let mut conn = list_during_a_question(&f, || thread::sleep(Duration::from_millis(4500)));

    assert_eq!(read_reply(&mut conn), listing(0));
    assert!(f.log.logged(&format!("{UNIT} unlock - - deadline")));
    assert_eq!(f.tmux.showings(), 1);
}

#[test]
fn vault_unlocked_elsewhere_during_the_wait_needs_no_screen() {
    let f = Filter::start_with_screen("45");
    let mut conn = list_during_a_question(&f, || fs::write(stamp(&f), "\n").unwrap());

    assert_eq!(read_reply(&mut conn), listing(0));
    assert!(f.log.logged(&format!("{UNIT} unlock - - no-keys")));
    assert_eq!(f.tmux.showings(), 1);
}

#[test]
fn vault_unlocked_elsewhere_ends_the_queue_for_a_terminal() {
    let f = Filter::start_with_screen("45");

    f.set_keys(&[0]);
    f.tmux.set("list-clients", "", 0);

    let mut conn = f.send_listing();

    assert!(wait_until(|| !f.tmux.calls().is_empty(), WAIT));
    fs::write(stamp(&f), "\n").unwrap();
    assert_eq!(read_reply(&mut conn), listing(0));
    assert!(f.log.logged(&format!("{UNIT} unlock - - no-keys")));
    assert_eq!(f.tmux.showings(), 0);
}

#[test]
fn unlock_program_that_cannot_start_shows_no_screen() {
    let f = Filter::start_with_screen("4");

    f.remove_unlock_program();
    f.set_keys(&[0]);

    assert_eq!(read_reply(&mut f.send_listing()), listing(0));
    assert!(
        f.log
            .lines()
            .contains(&format!("{UNIT} unlock - - spawn-failed"))
    );
    assert_eq!(f.tmux.showings(), 0);
}

#[test]
fn without_a_usable_phrase_or_a_terminal_the_unlock_program_starts_as_before() {
    let secret = "purple\u{e9}";

    for name in [
        "no phrase",
        "no terminal",
        "not ASCII",
        "readable by others",
        "missing",
    ] {
        let terminal = name != "no terminal";
        let f = Filter::spawn("confirm", "/repo", Some("45"), |command, tmux, runtime| {
            let phrase = runtime.join("phrase");

            if name == "no phrase" {
                in_terminal(command, tmux, runtime);
            } else {
                with_phrase(command, tmux, runtime);
            }

            match name {
                "no terminal" => {
                    command.env_remove("CLAUDE_JAIL_TMUX");
                }
                "not ASCII" => fs::write(phrase, secret).unwrap(),
                "readable by others" => {
                    fs::set_permissions(phrase, fs::Permissions::from_mode(0o644)).unwrap();
                }
                "missing" => fs::remove_file(phrase).unwrap(),
                _ => {}
            }

            command.stderr(fs::File::create(runtime.join("stderr")).unwrap());
        });

        if name == "no phrase" || name == "no terminal" {
            write_marker(&f);
        }

        f.set_keys(&[0]);

        let mut conn = f.send_listing();

        assert!(wait_until(|| f.launches() == ["0"], 5), "{name}");

        let vars = f.launch_env();

        assert!(vars.contains(&"DISPLAY=:test".to_string()), "{name}");
        assert!(
            vars.iter()
                .any(|var| var.starts_with("CLAUDE_UNLOCK_UNTIL=")),
            "{name}"
        );
        f.set_keys(&[1]);
        assert_eq!(read_reply(&mut conn), listing(1), "{name}");

        let full = seconds(&ask_or_zenity(&f, &mut conn, terminal));

        assert!((41..=45).contains(&full), "{name}: {full}");
        assert_eq!(f.launches(), ["0"], "{name}");

        let logged = fs::read_to_string(f.sock.with_file_name("stderr")).unwrap();
        let path = f.sock.with_file_name("phrase");

        assert_eq!(
            logged.contains(path.to_str().unwrap()),
            terminal && name != "no phrase",
            "{name}: {logged}"
        );
        assert!(!logged.contains("purple"), "{name}: {logged}");
    }
}

fn ask_or_zenity(f: &Filter, conn: &mut UnixStream, terminal: bool) -> Vec<String> {
    if terminal {
        return ask_signature(f, conn);
    }

    conn.write_all(&string(&git_signature())).unwrap();
    assert_eq!(read_reply(conn)[0], SIGN_RESPONSE);

    let timeout = f
        .zenity
        .args()
        .iter()
        .find_map(|arg| arg.strip_prefix("--timeout=").map(String::from))
        .unwrap();

    vec!["ask".to_string(), timeout]
}
