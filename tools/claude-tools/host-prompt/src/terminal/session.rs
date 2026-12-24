//! A question shown in its own tmux session, which the client is switched to until it is answered.

use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, fs, io, process, str, thread};

use host_service::wait;

use super::display::{Client, TMUX_TIMEOUT, Terminal, is_id};
use super::program::PROMPT_ARG;
use super::wire::{CONNECT_TIMEOUT, encode, exchange};
use crate::answer::Answer;
use crate::limits::{OUTPUT_LIMIT, seconds_left};

const CLIENT_RETRY: Duration = Duration::from_secs(1);
const QUEUE_FLOOR: Duration = Duration::from_secs(15);
const REPLY_LIMIT: usize = 16;

struct Shown<'a> {
    terminal: &'a Terminal,
    client: &'a Client,
    socket: &'a Path,
    session: Option<String>,
}

impl Shown<'_> {
    fn tmux(&self, args: &[&str]) -> bool {
        wait(
            self.terminal.command().args(args),
            Instant::now() + TMUX_TIMEOUT,
            OUTPUT_LIMIT,
        )
        .is_some_and(|(status, _)| status.success())
    }
}

impl Drop for Shown<'_> {
    fn drop(&mut self) {
        // A client whose session is destroyed may be detached, so it goes back first.
        if let Some(session) = &self.session {
            let client = self.client;

            self.tmux(&["switch-client", "-c", &client.name, "-t", &client.session]);
            self.tmux(&["kill-session", "-t", session]);
        }

        let _ = fs::remove_file(self.socket);
    }
}

impl Terminal {
    #[expect(
        clippy::too_many_lines,
        reason = "the order in which it releases the terminal lock and the prompt session is the protocol between concurrent prompts"
    )]
    #[expect(
        clippy::too_many_arguments,
        reason = "the prompt's timeout and the parts of one question, with no other caller to share a type with"
    )]
    pub(crate) fn show(
        &self,
        timeout: u32,
        kind: &str,
        options: &[&str],
        text: &str,
        cells: &[&str],
        deadline: Instant,
        alive: &dyn Fn() -> bool,
    ) -> Option<Result<String, Answer>> {
        let guard = deadline + Duration::from_secs(10) + TMUX_TIMEOUT;
        let floor = QUEUE_FLOOR.min(Duration::from_secs(timeout.into()) / 2);
        let exe = env::current_exe().ok()?;

        self.private_dir()?;

        // The own pane goes first, without its lock: its client sits on a prompt session only
        // while this helper's one prompt is open, and then this prompt is refused anyway.
        let latest = deadline - floor;
        let displayed;
        let mut waiting = None;
        let mut waited_for_child = false;
        let target = if self.display.is_none() || self.client().is_some() {
            self
        } else {
            displayed = self.displayed()?;
            // Only a marker for the launcher, so a file that cannot be opened does not stop the prompt.
            match self.wait_lock(latest) {
                Some(Ok((lock, waited))) => {
                    waiting = Some(lock);
                    waited_for_child = waited;
                }
                Some(Err(answer)) => return Some(Err(answer)),
                None => {}
            }
            &displayed
        };

        // Locked first: while a prompt shows, the client sits on the prompt session.
        let (lock, waited) = match target.lock(latest)? {
            Ok((lock, waited)) => (lock, waited || waited_for_child),
            Err(answer) => return Some(Err(answer)),
        };

        if waited && !alive() {
            return Some(Err(Answer::Refused));
        }

        // The meta session may have ended or moved while this prompt waited.
        if waited
            && target.socket.is_some()
            && self.displayed().is_none_or(|now| {
                (now.socket.as_ref(), &now.server, &now.pane)
                    != (target.socket.as_ref(), &target.server, &target.pane)
            })
        {
            return None;
        }

        // After a wait the client may still sit on the previous prompt's session.
        let client = target.client_until(if waited {
            latest.min(Instant::now() + CLIENT_RETRY)
        } else {
            Instant::now()
        })?;

        if waited && Instant::now() > latest {
            return Some(Err(Answer::Refused));
        }

        let question = encode(
            kind,
            seconds_left(deadline),
            options,
            text,
            &self.context(),
            cells,
        )?;
        let socket = self.dir.join(format!("{}.sock", process::id()));
        let _ = fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).ok()?;
        let mut shown = Shown {
            terminal: target,
            client: &client,
            socket: &socket,
            session: None,
        };
        let (status, out) = wait(
            target
                .command()
                .args(["-N", "new-session", "-d", "-P", "-F", "#{session_id}", "--"])
                .arg(&exe)
                .arg(PROMPT_ARG)
                .arg(&socket),
            Instant::now() + TMUX_TIMEOUT,
            OUTPUT_LIMIT,
        )?;
        let session = str::from_utf8(&out).ok()?.strip_suffix('\n')?;

        if !is_id(session, '$') {
            return None;
        }

        shown.session = Some(session.to_string());

        if !status.success() || !shown.tmux(&["switch-client", "-c", &client.name, "-t", session]) {
            return None;
        }

        let mut stream = accept(&listener, Instant::now() + CONNECT_TIMEOUT)?;
        let reply = exchange(&mut stream, &question, REPLY_LIMIT + cells.len(), guard);

        // The prompt program waits for this close, so its session outlives the switch back.
        drop(shown);
        drop(lock);
        drop(waiting);
        drop(stream);

        Some(Ok(reply.unwrap_or_default()))
    }
}

fn accept(listener: &UnixListener, deadline: Instant) -> Option<UnixStream> {
    listener.set_nonblocking(true).ok()?;

    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).ok()?;

                return Some(stream);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::path::PathBuf;

    use nix::errno::Errno;
    use nix::fcntl::{Flock, FlockArg};
    use nix::sys::stat::Mode;
    use nix::unistd::mkfifo;
    use test_support::{Tmux, flock_waiter, wait_until};

    use super::*;
    use crate::prompt::tests::assert_left;
    use crate::terminal::fixture::{KILL, ROWS, SCREEN, setup};
    use crate::terminal::wire::read_frame;

    fn ask(name: &str, options: &[&str], reply: &str) -> (Answer, Vec<String>, Tmux, PathBuf) {
        let (prompt, tmux, z, socket) = setup(name, 5);
        let start = Instant::now();
        let (answer, question) = thread::scope(|s| {
            let program = s.spawn(|| tmux.answer(reply));

            (
                prompt.ask(options, "run?\nnow", &|| true),
                program.join().unwrap(),
            )
        });

        assert_left(&question[1], 5, start);
        assert!(!socket.exists());
        assert!(z.args().is_empty());
        assert!(lock(&socket).is_ok());

        (answer, question, tmux, socket)
    }

    fn lock(socket: &Path) -> Result<Flock<File>, (File, Errno)> {
        let file = File::create(socket.with_file_name("77.3.lock")).unwrap();

        Flock::lock(file, FlockArg::LockExclusiveNonblock)
    }

    fn pick(name: &str, reply: &str) -> Result<Vec<bool>, Answer> {
        let (prompt, tmux, z, _) = setup(name, 5);
        let start = Instant::now();
        let (picked, question) = thread::scope(|s| {
            let program = s.spawn(|| tmux.answer(reply));

            (
                prompt.pick(&["--title=T"], "start?", &ROWS, &|| true),
                program.join().unwrap(),
            )
        });

        assert_left(&question[1], 5, start);
        assert_eq!(
            question,
            [
                "pick",
                &question[1],
                "T",
                "",
                "start?",
                SCREEN,
                "/r/a",
                "new",
                "alpha",
                "/r/b",
                "",
                "beta"
            ]
        );
        assert!(z.args().is_empty());

        picked
    }

    const BACK: [&str; 5] = ["switch-client", "-c", "/dev/pts/9", "-t", "$0"];

    #[test]
    fn terminal_allows() {
        let (answer, question, tmux, socket) = ask("allow", &["--title=T", "--width=9"], "allow");
        let exe = env::current_exe().unwrap();

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(
            question,
            ["ask", &question[1], "T", "", "run?\nnow", SCREEN]
        );
        assert_eq!(
            tmux.calls(),
            [
                vec![
                    "list-clients",
                    "-t",
                    "%3",
                    "-F",
                    "#{client_activity} #{session_id} #{client_name}",
                ],
                vec!["capture-pane", "-p", "-t", "%3", "-S", "-500"],
                vec![
                    "-N",
                    "new-session",
                    "-d",
                    "-P",
                    "-F",
                    "#{session_id}",
                    "--",
                    exe.to_str().unwrap(),
                    "prompt",
                    socket.to_str().unwrap(),
                ],
                vec!["switch-client", "-c", "/dev/pts/9", "-t", "$1"],
                BACK.to_vec(),
                KILL.to_vec(),
            ]
        );
    }

    #[test]
    fn terminal_cleans_up_before_closing_the_stream() {
        let (prompt, tmux, z, socket) = setup("cleanup", 5);
        let (answer, (calls, unlocked, socket_left)) = thread::scope(|s| {
            let program = s.spawn(|| {
                let mut stream = tmux.connect();

                read_frame(&mut stream).unwrap();
                stream.write_all(b"allow\n").unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                assert_eq!(stream.read(&mut [0]).unwrap(), 0);

                (tmux.calls(), lock(&socket).is_ok(), socket.exists())
            });

            (prompt.ask(&[], "run?", &|| true), program.join().unwrap())
        });

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(calls[calls.len() - 2..], [BACK.to_vec(), KILL.to_vec()]);
        assert!(unlocked);
        assert!(!socket_left);
        assert!(z.args().is_empty());
    }

    #[test]
    fn terminal_denies() {
        assert_eq!(ask("deny", &[], "deny").0, Answer::Denied);
    }

    #[test]
    fn terminal_takes_the_extra_button() {
        let (answer, question, ..) = ask("extra", &["--extra-button=Window"], "extra");

        assert_eq!(answer, Answer::Extra);
        assert_eq!(
            question,
            ["ask", &question[1], "", "Window", "run?\nnow", SCREEN]
        );
    }

    #[test]
    fn terminal_denies_extra_without_an_extra_button() {
        assert_eq!(ask("no-extra", &[], "extra").0, Answer::Denied);
    }

    #[test]
    fn terminal_denies_a_pick_reply_to_a_question() {
        assert_eq!(ask("pick-reply", &[], "pick 1").0, Answer::Denied);
    }

    fn hold(socket: &Path, tmux: &Tmux) -> Flock<File> {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(socket.parent().unwrap())
            .unwrap();

        // While another prompt shows, the jail's client sits on the prompt session.
        tmux.set("list-clients", "", 0);

        lock(socket).unwrap()
    }

    fn queued(socket: &Path) -> bool {
        flock_waiter(&socket.with_file_name("77.3.lock"), 10)
    }

    #[test]
    fn terminal_waits_then_shows_with_the_remaining_seconds() {
        let (prompt, tmux, z, socket) = setup("queued", 10);
        let held = hold(&socket, &tmux);
        let checks = Cell::new(0);
        let alive = || {
            checks.set(checks.get() + 1);
            true
        };
        let (answer, question) = thread::scope(|s| {
            let program = s.spawn(|| {
                assert!(queued(&socket));
                thread::sleep(Duration::from_millis(1500));
                drop(held);
                // The client comes back only after the lock is free, as when the other prompt closes.
                assert!(wait_until(|| !tmux.calls().is_empty(), 10));
                tmux.set("list-clients", "1 $0 /dev/pts/9\n", 0);
                tmux.answer("allow")
            });

            (prompt.ask(&[], "run?", &alive), program.join().unwrap())
        });
        let left: u32 = question[1].parse().unwrap();

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(checks.get(), 1);
        assert!((4..=9).contains(&left), "{left}");
        assert!(z.args().is_empty());
    }

    #[test]
    fn terminal_refuses_below_the_floor_after_a_wait() {
        let (prompt, tmux, z, socket) = setup("locked", 2);
        let held = hold(&socket, &tmux);
        let start = Instant::now();

        assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::Refused);
        assert_eq!(
            prompt.pick(&[], "start?", &ROWS, &|| true),
            Err(Answer::Refused)
        );
        assert!(start.elapsed() >= Duration::from_secs(2));
        assert!(tmux.calls().is_empty());
        assert!(z.args().is_empty());
        assert!(!prompt.is_open());

        drop(held);

        // Locked 1.5 seconds before the floor at 5 seconds, but the client list arrives after it.
        let (prompt, tmux, z, socket) = setup("locked-late", 10);
        let held = hold(&socket, &tmux);
        let clients = tmux.path().with_file_name("list-clients.out");
        let checks = Cell::new(0);
        let alive = || {
            checks.set(checks.get() + 1);
            true
        };

        fs::remove_file(&clients).unwrap();
        mkfifo(&clients, Mode::from_bits_truncate(0o600)).unwrap();

        let start = Instant::now();
        let answer = thread::scope(|s| {
            s.spawn(|| {
                let mut writer = None;

                assert!(queued(&socket));
                thread::sleep(
                    (start + Duration::from_millis(3500)).saturating_duration_since(Instant::now()),
                );
                drop(held);
                // Opening without a reader fails instead of blocking, so a missing reader cannot hang the test.
                assert!(wait_until(
                    || {
                        writer = fs::OpenOptions::new()
                            .write(true)
                            .custom_flags(libc::O_NONBLOCK)
                            .open(&clients)
                            .ok();
                        writer.is_some()
                    },
                    10
                ));
                thread::sleep(
                    (start + Duration::from_secs(7)).saturating_duration_since(Instant::now()),
                );
                writer.unwrap().write_all(b"1 $0 /dev/pts/9\n").unwrap();
            });

            prompt.ask(&[], "run?", &alive)
        });

        assert_eq!(answer, Answer::Refused);
        assert_eq!(checks.get(), 1);
        assert_eq!(tmux.calls().len(), 1);
        assert!(z.args().is_empty());
    }

    #[test]
    fn terminal_refuses_a_queued_prompt_whose_requester_left() {
        let (prompt, tmux, z, socket) = setup("requester-left", 10);
        let held = hold(&socket, &tmux);
        let checks = Cell::new(0);
        let alive = || {
            checks.set(checks.get() + 1);
            false
        };
        let answer = thread::scope(|s| {
            s.spawn(|| {
                assert!(queued(&socket));
                drop(held);
            });

            prompt.ask(&[], "run?", &alive)
        });

        assert_eq!(answer, Answer::Refused);
        assert_eq!(checks.get(), 1);
        assert!(tmux.calls().is_empty());
        assert!(z.args().is_empty());
        assert!(!prompt.is_open());
    }

    #[test]
    fn terminal_shows_a_short_prompt_that_did_not_wait() {
        let (prompt, tmux, z, _) = setup("short", 5);
        let checks = Cell::new(0);
        let alive = || {
            checks.set(checks.get() + 1);
            false
        };
        let start = Instant::now();
        let (answer, question) = thread::scope(|s| {
            let program = s.spawn(|| tmux.answer("allow"));

            (prompt.ask(&[], "run?", &alive), program.join().unwrap())
        });

        assert_eq!(answer, Answer::Allowed);
        assert_left(&question[1], 5, start);
        assert_eq!(checks.get(), 0);
        assert!(z.args().is_empty());
    }

    #[test]
    fn terminal_refuses_a_second_prompt_of_the_same_process() {
        let (prompt, tmux, z, _) = setup("second", 5);
        let answer = thread::scope(|s| {
            let first = s.spawn(|| prompt.ask(&[], "run?", &|| true));

            assert!(wait_until(|| prompt.is_open(), 10));
            assert_eq!(prompt.ask(&[], "again?", &|| true), Answer::Refused);
            assert_eq!(
                prompt.pick(&[], "start?", &ROWS, &|| true),
                Err(Answer::Refused)
            );
            assert!(prompt.is_open());
            tmux.answer("allow");

            first.join().unwrap()
        });

        assert_eq!(answer, Answer::Allowed);
        assert!(z.args().is_empty());
    }

    #[test]
    fn terminal_gives_zenity_the_remaining_seconds_after_a_wait() {
        let (prompt, tmux, z, socket) = setup("queued-zenity", 10);
        let held = hold(&socket, &tmux);
        let answer = thread::scope(|s| {
            s.spawn(|| {
                assert!(queued(&socket));
                thread::sleep(Duration::from_millis(1500));
                drop(held);
            });

            prompt.ask(&[], "run?", &|| true)
        });
        let timeout = z
            .args()
            .iter()
            .find_map(|arg| arg.strip_prefix("--timeout=")?.parse::<u32>().ok())
            .unwrap();

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(z.prompts(), ["run?"]);
        // 10 seconds less the 1.5 waited and the second spent looking for the client.
        assert!((1..=8).contains(&timeout), "{timeout}");
    }

    #[test]
    fn terminal_shows_zenity_without_a_client() {
        let (prompt, tmux, z, _) = setup("no-client", 5);

        tmux.set("list-clients", "", 0);

        assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::Allowed);
        assert_eq!(z.prompts(), ["run?"]);
        assert_eq!(tmux.calls().len(), 1);
    }

    #[test]
    fn terminal_shows_zenity_when_new_session_fails() {
        let (prompt, tmux, z, socket) = setup("no-session", 5);

        tmux.set("new-session", "", 1);

        assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::Allowed);
        assert_eq!(z.prompts(), ["run?"]);
        assert_eq!(tmux.calls().len(), 3);
        assert!(!socket.exists());
    }

    #[test]
    fn terminal_shows_zenity_and_kills_the_session_when_switch_client_fails() {
        let (prompt, tmux, z, socket) = setup("no-switch", 5);

        tmux.set("switch-client", "", 1);

        assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::Allowed);
        assert_eq!(z.prompts(), ["run?"]);
        assert_eq!(tmux.calls()[4..], [BACK.to_vec(), KILL.to_vec()]);
        assert!(!socket.exists());
    }

    #[test]
    fn terminal_shows_zenity_and_kills_the_session_without_a_connection() {
        let (prompt, tmux, z, socket) = setup("no-connection", 5);

        assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::Allowed);
        assert_eq!(z.prompts(), ["run?"]);
        assert_eq!(tmux.calls()[4..], [BACK.to_vec(), KILL.to_vec()]);
        assert!(!socket.exists());
    }

    #[test]
    fn terminal_denies_on_eof() {
        let (prompt, tmux, z, _) = setup("eof", 5);
        let answer = thread::scope(|s| {
            s.spawn(|| drop(tmux.connect()));

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::Denied);
        assert!(z.args().is_empty());
    }

    #[test]
    fn terminal_denies_a_silent_program_at_the_guard_and_kills_its_session() {
        let (prompt, tmux, z, _) = setup("silent", 0);
        let answer = thread::scope(|s| {
            let program = s.spawn(|| tmux.connect());
            let answer = prompt.pick(&[], "start?", &ROWS, &|| true);

            drop(program.join().unwrap());

            answer
        });

        assert_eq!(answer, Err(Answer::Denied));
        assert!(z.args().is_empty());
        assert_eq!(tmux.calls()[4..], [BACK.to_vec(), KILL.to_vec()]);
        assert!(!prompt.is_open());
    }

    #[test]
    fn terminal_pick_follows_the_bits() {
        assert_eq!(pick("bits", "pick 01"), Ok(vec![false, true]));
    }

    #[test]
    fn terminal_pick_denies_a_wrong_length() {
        assert_eq!(pick("length", "pick 1"), Err(Answer::Denied));
    }

    #[test]
    fn terminal_pick_denies_non_binary_bits() {
        assert_eq!(pick("binary", "pick 12"), Err(Answer::Denied));
    }

    #[test]
    fn terminal_pick_denies_deny_and_allow() {
        assert_eq!(pick("pick-deny", "deny"), Err(Answer::Denied));
        assert_eq!(pick("pick-allow", "allow"), Err(Answer::Denied));
    }
}
