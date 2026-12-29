use std::ffi::OsString;
use std::fs::{self, File, Permissions};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use host_prompt::Silence;
use nix::sys::signal::{Signal, kill};
use nix::sys::stat::{Mode, umask};
use nix::unistd::{Pid, mkfifo};
use test_support::{WAIT, bash, wait_until};

use crate::fixture::{Broker, HOST_EXEC, UNIT, in_terminal, run, text};

pub(crate) const PHRASE: &str = "blue heron 42";

/// Waits for the vault, which is open once the file `open` exists, like `claude-unlock-wait`.
pub(crate) const WAITS: &str = r#"p=$CLAUDE_UNLOCK_PIPE; until [[ -e open ]]; do [[ -p $p ]] || exit 1; printf l >"$p"; sleep 0.3; done; printf u >"$p""#;

/// Turns the unlock screen on, with the program `unlock` in `base`.
pub(crate) fn with_unlock(base: &Path, command: &mut Command) {
    let phrase = base.join("phrase");

    fs::write(&phrase, PHRASE).unwrap();
    fs::set_permissions(&phrase, Permissions::from_mode(0o600)).unwrap();
    command
        .arg("--unlock")
        .arg(base.join("unlock"))
        .arg("--unlock-phrase")
        .arg(phrase);
}

fn start(setup: impl FnOnce(&Path, &mut Command)) -> Broker {
    Broker::spawn(&bash(), |base, command| {
        with_unlock(base, command);
        in_terminal(command);
        command.arg("--tmux").arg(base.join("tmux"));
        setup(base, command);
    })
}

fn runtime(b: &Broker) -> &Path {
    b.sock.parent().unwrap()
}

fn silence(b: &Broker) -> Silence {
    Silence::new(runtime(b), UNIT)
}

fn left(b: &Broker) -> Vec<OsString> {
    fs::read_dir(runtime(b).join("claude-host-exec"))
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().file_name())
        .collect()
}

fn stamped(b: &Broker) -> bool {
    runtime(b).join("claude-prompt/unlocked").exists()
}

fn allowed(b: &Broker, cmd: &str) -> (i32, String, String) {
    thread::scope(|s| {
        let request = s.spawn(|| b.host_run(cmd));

        b.tmux.answer("allow");

        request.join().unwrap()
    })
}

/// What the broker logged about its unlock screens.
fn outcomes(b: &Broker) -> Vec<String> {
    b.log
        .lines()
        .iter()
        .filter_map(|line| line.strip_prefix(&format!("{UNIT} unlock ")))
        .map(|line| line.split_once(" cmd=\"").unwrap().0.to_string())
        .collect()
}

fn has_outcomes(b: &Broker, expected: &[&str]) {
    assert!(
        wait_until(|| outcomes(b) == expected, 20),
        "{:?}",
        b.log.lines()
    );
}

/// `cmd` once the file `go` exists.
fn on_go(cmd: &str) -> String {
    format!("until [[ -e go ]]; do sleep 0.1; done; {cmd}")
}

/// Whether the broker ended the question, which leaves its `stream` without a writer.
fn ended(stream: &mut UnixStream) -> bool {
    stream
        .set_read_timeout(Some(Duration::from_secs(WAIT)))
        .unwrap();

    matches!(stream.read(&mut [0]), Ok(0))
}

#[test]
fn a_locked_vault_raises_the_screen_with_the_approved_command() {
    let b = start(|_, _| {});
    let (result, question) = thread::scope(|s| {
        let request = s.spawn(|| b.host_run(WAITS));
        let (mut stream, _) = b.tmux.question();

        thread::sleep(Duration::from_secs(2));
        stream.write_all(b"allow\n").unwrap();
        drop(stream);

        let question = b.tmux.answer("unlocked");

        assert!(wait_until(|| stamped(&b), WAIT));
        // The command still writes `l` until its next check, which is no new request.
        thread::sleep(Duration::from_secs(3));
        assert_eq!(b.tmux.showings(), 2);
        fs::write(b.root.join("open"), "").unwrap();

        (request.join().unwrap(), question)
    });
    let rows: Vec<&str> = question[4].lines().collect();

    assert_eq!(result, run(0, "", ""));
    assert_eq!(
        [&question[0], &question[2]],
        ["unlock", "app: Vault locked"]
    );
    // Counted from the arrival of the request.
    assert!(question[1].parse::<u32>().unwrap() <= 43);
    assert!(rows[0].starts_with(&format!("Claude jail {UNIT} ")));
    assert!(question[4].contains(&format!("\n\n» {}\n» ", &WAITS[..71])));
    assert!(question[4].contains("\n\ncwd:\n» "));
    assert!(Path::new(&question[6]).ends_with("unlock"));
    assert_eq!(question[7], PHRASE);
    has_outcomes(&b, &["shown", "unlocked"]);
    assert!(b.zenity.prompts().is_empty());
    assert!(left(&b).is_empty());
}

#[test]
fn each_command_has_a_private_fifo_until_it_ends() {
    let b = start(|_, command| {
        // SAFETY: the closure runs between fork and exec and only calls umask.
        unsafe {
            command.pre_exec(|| {
                umask(Mode::all());
                Ok(())
            });
        }
    });
    // It leaves a regular file there, as a write that raced with a removal would.
    let cmd = r#"p=$CLAUDE_UNLOCK_PIPE; stat -c '%F %a' -- "$p" "${p%/*}"; echo "$p"; for fd in /proc/$$/fd/*; do [[ $(readlink "$fd") == "$p" ]] && echo inherited; done; rm -- "$p"; echo l >"$p""#;
    let paths: Vec<String> = [0; 2]
        .map(|_| {
            let (code, out, err) = allowed(&b, cmd);
            let lines: Vec<&str> = out.lines().collect();

            assert_eq!((code, err.as_str()), (0, ""));
            assert_eq!(lines[..2], ["fifo 600", "directory 700"]);
            assert_eq!(lines.len(), 3, "{out}");
            assert!(Path::new(lines[2]).starts_with(runtime(&b).join("claude-host-exec")));
            assert!(left(&b).is_empty());

            lines[2].to_string()
        })
        .into();

    assert_ne!(paths[0], paths[1]);
}

#[test]
fn an_open_vault_ends_the_question_and_every_silence() {
    let b = start(|_, _| {});
    let other = Silence::new(runtime(&b), "claude-jail-other");
    // The vault was open before and has been locked since.
    let cmd = format!("printf u >\"$CLAUDE_UNLOCK_PIPE\"; sleep 1; {WAITS}; sleep 1; [[ -p $p ]]");

    thread::scope(|s| {
        let request = s.spawn(|| b.host_run(&cmd));

        b.tmux.answer("allow");

        let (mut stream, _) = b.tmux.question();

        assert!(stamped(&b));
        other.deny().unwrap();
        assert!(other.is_silent());
        fs::write(b.root.join("open"), "").unwrap();
        assert!(ended(&mut stream));
        assert!(!other.is_silent());
        drop(stream);
        assert_eq!(request.join().unwrap(), run(0, "", ""));
        assert!(!silence(&b).is_silent());
    });
}

#[test]
fn a_deny_silences_the_session_until_the_next_unlock() {
    let b = start(|_, _| {});
    let is_fifo = "[[ $CLAUDE_UNLOCK_PIPE && -p $CLAUDE_UNLOCK_PIPE ]]";

    thread::scope(|s| {
        let request = s.spawn(|| b.host_run(WAITS));

        b.tmux.answer("allow");
        b.tmux.answer("deny");
        assert_eq!(request.join().unwrap(), run(1, "", ""));
    });

    assert!(silence(&b).is_silent());
    assert_eq!(
        allowed(&b, "[[ $CLAUDE_UNLOCK_PIPE && ! -e $CLAUDE_UNLOCK_PIPE ]]"),
        run(0, "", "")
    );
    assert_eq!(b.tmux.showings(), 3);
    has_outcomes(&b, &["shown", "denied", "silent"]);
    silence(&b).note_unlock().unwrap();
    assert_eq!(allowed(&b, is_fifo), run(0, "", ""));

    silence(&b).deny().unwrap();
    assert_eq!(allowed(&b, is_fifo).0, 1);
    File::options()
        .write(true)
        .open(runtime(&b).join(format!("claude-prompt/{UNIT}.unlock-denied")))
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(8 * 60 * 60))
        .unwrap();
    assert_eq!(allowed(&b, is_fifo), run(0, "", ""));
}

#[test]
fn a_deny_elsewhere_in_the_session_reaches_a_running_command() {
    let b = start(|_, _| {});

    thread::scope(|s| {
        let request = s.spawn(|| b.host_run(&on_go(WAITS)));

        b.tmux.answer("allow");
        silence(&b).deny().unwrap();
        fs::write(b.root.join("go"), "").unwrap();
        assert_eq!(request.join().unwrap(), run(1, "", ""));
    });

    assert_eq!(b.tmux.showings(), 1);
    has_outcomes(&b, &["silent"]);
}

#[test]
fn a_question_that_is_open_only_delays_the_screen() {
    let b = start(|_, _| {});

    thread::scope(|s| {
        let request = s.spawn(|| b.host_run(&on_go(WAITS)));

        b.tmux.answer("allow");
        // Until then the prompt can still be open and refuse the second request.
        assert!(wait_until(|| left(&b).len() == 1, WAIT));

        let second = s.spawn(|| b.host_run("true"));
        let (mut stream, question) = b.tmux.question();

        assert_eq!(question[0], "ask");
        fs::write(b.root.join("go"), "").unwrap();
        thread::sleep(Duration::from_secs(3));
        assert_eq!(b.tmux.showings(), 2);
        stream.write_all(b"deny\n").unwrap();
        drop(stream);
        assert_eq!(second.join().unwrap().0, 125);

        assert_eq!(b.tmux.answer("unlocked")[0], "unlock");
        fs::write(b.root.join("open"), "").unwrap();
        assert_eq!(request.join().unwrap(), run(0, "", ""));
    });
}

#[test]
fn a_command_that_stops_waiting_loses_its_own_fifo_only() {
    let b = start(|_, _| {});
    let gone =
        r#"p=$CLAUDE_UNLOCK_PIPE; printf 'x\nl' >"$p"; while [[ -p $p ]]; do sleep 0.1; done"#;
    let kept = r#"until [[ -e done ]]; do sleep 0.1; done; [[ -p $CLAUDE_UNLOCK_PIPE ]]"#;

    thread::scope(|s| {
        let other = s.spawn(|| b.host_run(kept));

        b.tmux.answer("allow");
        assert!(wait_until(|| left(&b).len() == 1, WAIT));

        let request = s.spawn(|| b.host_run(gone));

        b.tmux.answer("allow");

        let (mut stream, _) = b.tmux.question();
        let shown = Instant::now();

        assert!(ended(&mut stream));
        assert!(shown.elapsed() > Duration::from_secs(3));
        assert!(shown.elapsed() < Duration::from_secs(20));
        drop(stream);
        assert_eq!(request.join().unwrap(), run(0, "", ""));
        assert!(!silence(&b).is_silent() && !stamped(&b));
        fs::write(b.root.join("done"), "").unwrap();
        assert_eq!(other.join().unwrap(), run(0, "", ""));
    });
}

#[test]
fn no_screen_without_an_answer_from_tmux() {
    let b = start(|_, _| {});

    thread::scope(|s| {
        let request = s.spawn(|| b.host_run(&on_go(WAITS)));

        b.tmux.answer("allow");
        assert!(wait_until(|| left(&b).len() == 1, WAIT));
        b.tmux.set("list-clients", "", 1);
        fs::write(b.root.join("go"), "").unwrap();
        assert_eq!(request.join().unwrap(), run(1, "", ""));
    });

    assert!(!silence(&b).is_silent());
    assert!(b.zenity.prompts().is_empty());
}

#[test]
fn an_unlock_that_goes_on_is_not_asked_for_again() {
    let b = start(|_, _| {});

    thread::scope(|s| {
        let request = s.spawn(|| b.host_run(WAITS));

        b.tmux.answer("allow");
        b.tmux.answer("started");
        thread::sleep(Duration::from_secs(5));
        assert_eq!(b.tmux.showings(), 2);
        assert!(!stamped(&b));
        fs::write(b.root.join("open"), "").unwrap();
        assert_eq!(request.join().unwrap(), run(0, "", ""));
    });

    assert!(wait_until(|| stamped(&b), WAIT));
    has_outcomes(&b, &["shown", "started"]);
}

#[test]
fn a_screen_that_stays_does_not_hold_the_reply() {
    let b = start(|_, _| {});

    thread::scope(|s| {
        let request = s.spawn(|| {
            b.host_run(r#"printf l >"$CLAUDE_UNLOCK_PIPE"; until [[ -e go ]]; do sleep 0.1; done"#)
        });

        b.tmux.answer("allow");

        let (mut stream, _) = b.tmux.question();

        fs::write(b.root.join("go"), "").unwrap();
        assert_eq!(request.join().unwrap(), run(0, "", ""));
        assert!(left(&b).is_empty());
        assert!(ended(&mut stream));
    });
}

#[test]
fn a_flooded_fifo_raises_one_screen_and_does_not_hold_the_reply() {
    let b = start(|_, _| {});

    thread::scope(|s| {
        let request = s.spawn(|| {
            b.host_run(r#"yes l >"$CLAUDE_UNLOCK_PIPE" & until [[ -e go ]]; do sleep 0.1; done"#)
        });

        b.tmux.answer("allow");

        let (mut stream, _) = b.tmux.question();

        thread::sleep(Duration::from_secs(3));
        fs::write(b.root.join("go"), "").unwrap();
        assert_eq!(request.join().unwrap(), run(0, "", ""));
        assert!(ended(&mut stream));
    });

    assert_eq!(b.tmux.showings(), 2);
}

#[test]
fn stale_files_of_the_unit_go_at_the_start_and_the_rest_at_the_end() {
    let kept = [format!("{UNIT}.sock"), format!("{UNIT}2.1.unlock")];
    let mut dir = PathBuf::new();
    let mut b = start(|base, _| {
        // Where `Broker::spawn` puts the runtime directory.
        dir = Path::new("/tmp")
            .join(base.file_name().unwrap())
            .join("claude-host-exec");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, Permissions::from_mode(0o700)).unwrap();
        mkfifo(&dir.join(format!("{UNIT}.1.unlock")), Mode::S_IRWXU).unwrap();
        fs::write(dir.join(format!("{UNIT}.2.unlock")), "").unwrap();

        for name in &kept {
            fs::write(dir.join(name), "").unwrap();
        }
    });
    let names = || {
        let mut names = left(&b);

        names.sort();
        names
    };

    assert_eq!(names(), kept.each_ref().map(OsString::from));

    let mut client = b.client("sleep 60").spawn().unwrap();

    b.tmux.answer("allow");
    assert!(wait_until(|| names().len() == 3, WAIT));
    kill(Pid::from_raw(b.server.child.id() as i32), Signal::SIGTERM).unwrap();
    assert!(b.server.child.wait().unwrap().success());
    client.wait().unwrap();
    assert_eq!(
        fs::read_dir(&dir).unwrap().count(),
        kept.len(),
        "{:?}",
        left(&b)
    );
}

#[test]
fn a_command_gets_no_variable_when_no_screen_could_show() {
    let probe = "echo \"${CLAUDE_UNLOCK_PIPE-unset}\"";
    let unset = run(0, "unset\n", "");
    let inherited = |command: &mut Command| {
        command.env("CLAUDE_UNLOCK_PIPE", "/none");
    };
    let b = Broker::spawn(&bash(), |base, command| {
        in_terminal(command);
        inherited(command);
        command.arg("--tmux").arg(base.join("tmux"));
    });

    assert_eq!(allowed(&b, probe), unset);

    let b = Broker::spawn(&bash(), |base, command| {
        with_unlock(base, command);
        inherited(command);
    });

    assert_eq!(b.host_run(probe), unset);

    let b = start(|base, command| {
        inherited(command);
        fs::set_permissions(base.join("phrase"), Permissions::from_mode(0o644)).unwrap();
    });

    assert_eq!(allowed(&b, probe), unset);

    let lines = b.log.lines();

    assert!(
        lines
            .iter()
            .any(|line| line.starts_with(&format!("{UNIT} error unlock phrase: "))),
        "{lines:?}"
    );
    assert!(lines.iter().all(|line| !line.contains(PHRASE)));
}

#[test]
fn what_a_background_process_leaves_at_the_path_goes_with_it() {
    let b = start(|_, _| {});
    let cmd = r#"p=$CLAUDE_UNLOCK_PIPE; (trap '' TERM; while [[ -p $p ]]; do sleep 0.1; done; : >"$p"; : >late; sleep 1) >/dev/null 2>&1 &"#;

    assert_eq!(allowed(&b, cmd), run(0, "", ""));
    assert!(wait_until(|| b.root.join("late").exists(), WAIT));
    assert_eq!(left(&b).len(), 1);
    assert!(wait_until(|| left(&b).is_empty(), WAIT));
}

#[test]
fn a_wait_that_begins_behind_an_ended_screen_gets_its_own() {
    let b = start(|_, _| {});
    let cmd = format!("{WAITS}; rm open; {WAITS}");

    thread::scope(|s| {
        let request = s.spawn(|| b.host_run(&cmd));

        b.tmux.answer("allow");

        let (mut stream, _) = b.tmux.question();

        fs::write(b.root.join("open"), "").unwrap();
        assert!(ended(&mut stream));
        assert!(wait_until(|| !b.root.join("open").exists(), WAIT));
        thread::sleep(Duration::from_secs(2));
        assert_eq!(b.tmux.showings(), 2);
        drop(stream);

        assert_eq!(b.tmux.answer("unlocked")[0], "unlock");
        fs::write(b.root.join("open"), "").unwrap();
        assert_eq!(request.join().unwrap(), run(0, "", ""));
    });

    has_outcomes(&b, &["shown", "ended", "shown", "unlocked"]);
}

#[test]
fn a_command_whose_unlock_went_on_can_ask_again_after_it() {
    let b = start(|_, _| {});
    let cmd = format!("{WAITS}; rm open; {WAITS}");

    thread::scope(|s| {
        let request = s.spawn(|| b.host_run(&cmd));

        b.tmux.answer("allow");
        b.tmux.answer("started");
        has_outcomes(&b, &["shown", "started"]);
        fs::write(b.root.join("open"), "").unwrap();
        assert_eq!(b.tmux.answer("unlocked")[0], "unlock");
        fs::write(b.root.join("open"), "").unwrap();
        assert_eq!(request.join().unwrap(), run(0, "", ""));
    });
}

#[test]
fn a_deny_does_not_outlast_an_unlock_during_it() {
    for unlocked_first in [true, false] {
        let b = start(|_, _| {});

        thread::scope(|s| {
            let request = s.spawn(|| b.host_run(WAITS));

            b.tmux.answer("allow");

            let (mut stream, _) = b.tmux.question();

            if unlocked_first {
                fs::write(b.root.join("open"), "").unwrap();
                assert!(ended(&mut stream));
                stream.write_all(b"deny\n").unwrap();
            } else {
                stream.write_all(b"deny\n").unwrap();
                assert!(ended(&mut stream));
                fs::write(b.root.join("open"), "").unwrap();
            }

            // The screen stays until the program closes its end.
            assert_eq!(request.join().unwrap(), run(0, "", ""));
            drop(stream);
        });

        has_outcomes(&b, &["shown", "denied"]);
        assert!(wait_until(|| !silence(&b).is_silent(), 5));
        assert!(stamped(&b));
    }
}

#[test]
fn a_deny_that_cannot_be_written_still_silences_this_broker() {
    let b = start(|_, _| {});
    let is_fifo = "[[ -p $CLAUDE_UNLOCK_PIPE ]]";
    let opens = r#"until [[ -e go ]]; do sleep 0.1; done; printf u >"$CLAUDE_UNLOCK_PIPE"; until [[ -e done ]]; do sleep 0.1; done"#;

    thread::scope(|s| {
        let other = s.spawn(|| b.host_run(opens));

        b.tmux.answer("allow");
        assert!(wait_until(|| left(&b).len() == 1, WAIT));
        fs::create_dir(runtime(&b).join(format!("claude-prompt/{UNIT}.unlock-denied"))).unwrap();

        let request = s.spawn(|| b.host_run(WAITS));

        b.tmux.answer("allow");
        b.tmux.answer("deny");
        assert_eq!(request.join().unwrap(), run(1, "", ""));
        assert!(!silence(&b).is_silent());
        assert_eq!(allowed(&b, is_fifo).0, 1);

        fs::write(b.root.join("go"), "").unwrap();
        assert!(wait_until(|| stamped(&b), WAIT));
        assert_eq!(allowed(&b, is_fifo).0, 0);
        fs::write(b.root.join("done"), "").unwrap();
        assert_eq!(other.join().unwrap(), run(0, "", ""));
    });
}

#[test]
fn commands_that_wait_together_share_one_answer() {
    for (reply, code) in [("unlocked", 0), ("deny", 1)] {
        let b = start(|_, _| {});
        let cmd = on_go(WAITS);

        thread::scope(|s| {
            let requests = [1, 2].map(|count| {
                let request = s.spawn(|| b.host_run(&cmd));

                b.tmux.answer("allow");
                assert!(wait_until(|| left(&b).len() == count, WAIT));

                request
            });

            fs::write(b.root.join("go"), "").unwrap();

            let (mut stream, _) = b.tmux.question();

            // So that the other command was refused meanwhile.
            thread::sleep(Duration::from_secs(2));

            if code == 0 {
                fs::write(b.root.join("open"), "").unwrap();
                thread::sleep(Duration::from_secs(1));
            }

            stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
            drop(stream);

            for request in requests {
                assert_eq!(request.join().unwrap(), run(code, "", ""));
            }
        });

        assert_eq!(b.tmux.showings(), 3, "{reply}");
        assert_eq!(silence(&b).is_silent(), code == 1);
    }
}

#[test]
fn a_screen_whose_client_has_gone_tells_the_next_request_what_is_open() {
    let b = start(|_, _| {});
    let refused = |program: &str| {
        run(
            125,
            "",
            &format!(
                "{program}: refused, the vault's unlock screen is still open; repeat the request \
                 once it has closed\n"
            ),
        )
    };
    let mut client = b.client(WAITS).spawn().unwrap();

    b.tmux.answer("allow");

    let (mut stream, _) = b.tmux.question();

    client.kill().unwrap();
    client.wait().unwrap();
    assert!(ended(&mut stream));
    assert!(wait_until(|| left(&b).is_empty(), WAIT));
    assert_eq!(b.host_run("true"), refused("host-run"));
    assert_eq!(b.start_job("train"), refused("jail-job"));
    assert_eq!(b.job(&["list"]).0, 0);
    drop(stream);
    has_outcomes(&b, &["shown", "ended"]);
    assert_eq!(allowed(&b, "true"), run(0, "", ""));
}

#[test]
fn a_broker_that_is_stopped_does_not_wait_for_its_screen() {
    let mut b = start(|_, _| {});
    let mut client = b.client(WAITS).spawn().unwrap();

    b.tmux.answer("allow");

    let (mut stream, _) = b.tmux.question();
    let asked = Instant::now();

    kill(Pid::from_raw(b.server.child.id() as i32), Signal::SIGTERM).unwrap();
    assert!(b.server.child.wait().unwrap().success());
    assert!(asked.elapsed() < Duration::from_secs(20));
    client.wait().unwrap();
    assert!(ended(&mut stream));
    assert!(left(&b).is_empty());
}

#[test]
fn a_command_that_first_waits_after_its_deadline_gets_no_screen() {
    let b = Broker::spawn_with_timeout("6", &bash(), |base, command| {
        with_unlock(base, command);
        in_terminal(command);
        command.arg("--tmux").arg(base.join("tmux"));
    });
    let cmd = format!("while ((EPOCHSECONDS <= CLAUDE_UNLOCK_UNTIL)); do sleep 0.1; done; {WAITS}");

    assert_eq!(allowed(&b, &cmd), run(1, "", ""));
    assert_eq!(b.tmux.showings(), 1);
    has_outcomes(&b, &["ended"]);
}

#[test]
fn the_phrase_file_needs_an_absolute_path() {
    let out = Command::new(HOST_EXEC)
        .args(["serve", "--unlock", "/u", "--unlock-phrase", "phrase"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("not an absolute path"));
}
