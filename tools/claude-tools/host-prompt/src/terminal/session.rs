//! A question shown in its own tmux session, which a client is switched to until it is answered.

use std::cmp::Reverse;
use std::fs::File;
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, fs, io, mem, process, str, thread};

use host_service::wait;
use nix::fcntl::Flock;

use super::display::{Client, Lock, TMUX_TIMEOUT, Terminal, Unclear, is_id};
use super::program::PROMPT_ARG;
use super::wire::{CONNECT_TIMEOUT, EXPIRED, Exchange, Heard, encode};
use crate::answer::Answer;
use crate::limits::{OUTPUT_LIMIT, seconds_left};

const CHECK_EVERY: Duration = Duration::from_secs(1);
// More than CHECK_EVERY, so that a prompt of another process that looks once a second comes first.
const TURN: Duration = Duration::from_millis(1500);
// Less than this is too short to read a question that moved and wait out its quiet second.
const LEAST_LEFT: Duration = Duration::from_secs(2);
const CLOSE_WAIT: Duration = Duration::from_secs(5);
const QUEUE_FLOOR: Duration = Duration::from_secs(15);
const REPLY_LIMIT: usize = 16;
const DENY: &str = "deny";

pub(crate) struct Asked<'a> {
    pub(crate) kind: &'a str,
    pub(crate) options: &'a [&'a str],
    pub(crate) text: &'a str,
    pub(crate) cells: &'a [&'a str],
    pub(crate) deadline: Instant,
    pub(crate) alive: &'a dyn Fn() -> bool,
}

enum Outcome {
    Answered(String),
    Unanswered(Answer),
    Moved,
}

struct Look {
    // `None` when tmux failed.
    own: Option<Vec<Client>>,
    meta: Result<Option<(Terminal, Vec<Client>)>, Unclear>,
}

impl Look {
    fn meta(&self) -> Option<&(Terminal, Vec<Client>)> {
        self.meta.as_ref().ok()?.as_ref()
    }

    fn clients(&self) -> impl Iterator<Item = &Client> {
        let meta = self.meta().into_iter().flat_map(|(_, clients)| clients);

        self.own.iter().flatten().chain(meta)
    }

    fn choose<'a>(
        &'a self,
        own: &'a Terminal,
        newest: Option<&Client>,
    ) -> Option<(&'a Terminal, &'a Client)> {
        let own = self.own.iter().flatten().map(|client| (own, client));
        let meta = self
            .meta()
            .into_iter()
            .flat_map(|(meta, clients)| clients.iter().map(move |client| (meta, client)));

        own.clone()
            .chain(meta.clone())
            .find(|(_, client)| newest.is_some_and(|newest| client.is(newest)))
            .or_else(|| most_active(own))
            .or_else(|| most_active(meta))
    }

    // The meta pane when its view may show `target`, so that a prompt on it covers `target`.
    fn view(&self, target: &Terminal) -> Option<&Terminal> {
        self.meta()
            .filter(|_| target.socket.is_none())
            .map(|(meta, _)| meta)
    }

    // The client of a pane whose lock is held is on the other prompt's session.
    fn is_busy(&self, own: &Terminal) -> bool {
        own.is_busy() || self.meta().is_some_and(|(meta, _)| meta.is_busy())
    }
}

fn most_active<'a>(
    clients: impl Iterator<Item = (&'a Terminal, &'a Client)>,
) -> Option<(&'a Terminal, &'a Client)> {
    clients.min_by_key(|(_, client)| Reverse(client.activity))
}

struct Seen {
    since: u64,
    known: Vec<Client>,
    newest: Option<Client>,
    // Whether a prompt program got the question, so that it was on screen.
    on_screen: bool,
}

impl Seen {
    fn new() -> Self {
        Self {
            since: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            known: Vec::new(),
            newest: None,
            on_screen: false,
        }
    }

    // `newest` changes only for a client that attached since the question was asked, and once for
    // each, so clients that stay attached cannot pull the question back and forth.
    fn note<'a>(&mut self, clients: impl Iterator<Item = &'a Client>) {
        for client in clients {
            if self.known.iter().any(|known| known.is(client)) {
                continue;
            }

            if client.created >= self.since
                && self
                    .newest
                    .as_ref()
                    .is_none_or(|newest| client.created >= newest.created)
            {
                self.newest = Some(client.clone());
            }

            self.known.push(client.clone());
        }
    }

    // Only a question that was on screen can have been left unanswered.
    fn expired(&self) -> Answer {
        if self.on_screen {
            Answer::Denied
        } else {
            Answer::NoTerminal
        }
    }

    fn newest_in(&self, clients: &[Client]) -> bool {
        self.newest
            .as_ref()
            .is_some_and(|newest| clients.iter().any(|client| client.is(newest)))
    }
}

enum Place {
    OnPrompt,
    Shared,
    Elsewhere,
    Detached,
}

struct Shown<'a> {
    terminal: &'a Terminal,
    client: &'a Client,
    // The meta pane whose lock is held beside the one of `terminal`.
    view: Option<&'a Terminal>,
    socket: &'a Path,
    session: Option<String>,
    borrowed: bool,
    guests: Vec<Client>,
    // Whether keys typed while attaching may have reached the prompt, so no reply counts any more.
    stray_keys: bool,
    // Whether the last look failed, so that it may have missed such keys or a newer client.
    unclear: bool,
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

    fn open(&mut self) -> Option<UnixStream> {
        let exe = env::current_exe().ok()?;
        // Usually there is none, and one that stays makes the bind fail.
        let _ = fs::remove_file(self.socket);
        let listener = UnixListener::bind(self.socket).ok()?;
        let (status, out) = wait(
            self.terminal
                .new_session()
                .arg(&exe)
                .arg(PROMPT_ARG)
                .arg(self.socket),
            Instant::now() + TMUX_TIMEOUT,
            OUTPUT_LIMIT,
        )?;
        let session = str::from_utf8(&out).ok()?.strip_suffix('\n')?;

        if !is_id(session, '$') {
            return None;
        }

        self.session = Some(session.to_string());
        self.borrowed = true;

        if !status.success()
            || !self.tmux(&["switch-client", "-c", &self.client.name, "-t", session])
        {
            return None;
        }

        accept(&listener, Instant::now() + CONNECT_TIMEOUT)
    }

    fn place(&mut self) -> Option<Place> {
        let clients = self.terminal.server_clients()?;
        let (here, elsewhere): (Vec<Client>, Vec<Client>) = clients
            .into_iter()
            .partition(|client| Some(&client.session) == self.session.as_ref());
        let (own, guests): (Vec<Client>, Vec<Client>) =
            here.into_iter().partition(|client| client.is(self.client));

        self.stray_keys |= !guests.is_empty();
        self.guests = guests;
        self.borrowed &= !own.is_empty();

        Some(if own.is_empty() {
            if elsewhere.iter().any(|client| client.is(self.client)) {
                Place::Elsewhere
            } else {
                Place::Detached
            }
        } else if self.guests.is_empty() {
            Place::OnPrompt
        } else {
            Place::Shared
        })
    }

    fn return_clients(&mut self) {
        let own = mem::take(&mut self.borrowed).then_some(self.client);

        for client in own.into_iter().chain(&mem::take(&mut self.guests)) {
            self.tmux(&[
                "switch-client",
                "-c",
                &client.name,
                "-t",
                &self.client.session,
            ]);
        }
    }

    fn ran_out(&mut self) -> Outcome {
        Outcome::Unanswered(match self.place() {
            Some(Place::Detached) => Answer::NoTerminal,
            Some(Place::OnPrompt | Place::Shared | Place::Elsewhere) | None => Answer::Denied,
        })
    }

    // Whether `reply` is a denial that only the user it was shown to can have given.
    fn is_denial(&self, reply: &str) -> bool {
        reply == DENY && !self.stray_keys && !self.unclear
    }

    // The program ends at the half-closed stream, so what it sent before is read here and nothing
    // comes later. A denial the user gave still counts; anything else is asked again where the
    // question goes.
    fn take_down(&mut self, exchange: &mut Exchange) -> Outcome {
        self.return_clients();

        // A program that has already ended reads as closed below.
        let _ = exchange.stream.shutdown(Shutdown::Write);

        match exchange.hear(Instant::now() + CLOSE_WAIT) {
            Heard::Reply(reply) if self.is_denial(&reply) => Outcome::Answered(reply),
            Heard::Reply(_) | Heard::Nothing | Heard::Closed => Outcome::Moved,
        }
    }
}

impl Drop for Shown<'_> {
    fn drop(&mut self) {
        // A client whose session is destroyed may be detached, so every one goes back first.
        self.return_clients();

        if let Some(session) = &self.session {
            self.tmux(&["kill-session", "-t", session]);
        }

        // One that stays refuses connections, and the next prompt of this process replaces it.
        let _ = fs::remove_file(self.socket);
    }
}

impl Terminal {
    // The lock order between concurrent prompts: the wait lock comes first and is kept until
    // the answer, and the lock of a pane is taken only for a client seen on it and given back before
    // the question moves on. A client on a child's own pane may be the meta session's view, which
    // another prompt can cover, so the meta pane's lock is taken with the child's own: both or
    // neither, and none while a failed look leaves open whether there is a meta session. No prompt
    // blocks on a lock; it looks again after CHECK_EVERY, so neither one that waits for a terminal
    // nor one that queues keeps another from its client.
    pub(crate) fn show(&self, timeout: u32, asked: &Asked) -> Option<Result<String, Answer>> {
        let floor = QUEUE_FLOOR.min(Duration::from_secs(timeout.into()) / 2);
        let mut latest = asked.deadline - floor;
        let mut seen = Seen::new();
        let mut wait_lock = None;
        let mut waited = false;
        // The answer when no time is left for another look.
        let mut unshown = Answer::NoTerminal;

        self.private_dir()?;

        if self.yield_turn() && !(asked.alive)() {
            return Some(Err(Answer::Refused));
        }

        loop {
            if waited && !(asked.alive)() {
                return Some(Err(Answer::Refused));
            }

            let look = self.look();

            seen.note(look.clients());

            let choice = look.choose(self, seen.newest.as_ref());
            let queued = (look.meta.is_err()
                || choice.is_none_or(|(target, _)| target.socket.is_some()))
                && self.queues(&mut wait_lock);

            unshown = match choice {
                None => {
                    let busy = look.is_busy(self);

                    if !waited && look.own.is_none() && !busy {
                        return None;
                    }

                    if busy {
                        Answer::Refused
                    } else if look.own.is_none() || look.meta.is_err() {
                        seen.expired()
                    } else {
                        Answer::NoTerminal
                    }
                }
                Some(_) if queued => Answer::Refused,
                // The meta session's view may show the child's own pane.
                Some((target, _)) if target.socket.is_none() && look.meta.is_err() => {
                    seen.expired()
                }
                Some((target, client)) => {
                    let view = look.view(target);

                    match (target.lock(), view.map(Terminal::lock)) {
                        (Lock::Unavailable, _) | (_, Some(Lock::Unavailable)) => return None,
                        (Lock::Busy, _) => Answer::Refused,
                        (Lock::Held(_), Some(Lock::Busy)) => {
                            // The other prompt is not on this session's pane, so nothing else
                            // shows that this session waits.
                            self.queues(&mut wait_lock);

                            Answer::Refused
                        }
                        _ if waited && Instant::now() > latest => {
                            // Free only now, the lock is what kept the question off the screen.
                            if unshown == Answer::Refused && !seen.on_screen {
                                Answer::Refused
                            } else {
                                seen.expired()
                            }
                        }
                        (Lock::Held(lock), view_lock) => {
                            let locks = (lock, view_lock);

                            match self.show_on(target, client, view, locks, &mut seen, asked)? {
                                Outcome::Answered(reply) => return Some(Ok(reply)),
                                Outcome::Unanswered(answer) => return Some(Err(answer)),
                                Outcome::Moved => {
                                    // On screen before, it no longer gives up early.
                                    latest = asked.deadline - LEAST_LEFT;
                                    waited = true;
                                    continue;
                                }
                            }
                        }
                    }
                }
            };

            let left = latest.saturating_duration_since(Instant::now());

            if left.is_zero() {
                return Some(Err(unshown));
            }

            thread::sleep(CHECK_EVERY.min(left));
            waited = true;
        }
    }

    // Takes the wait lock unless it is `held` already. Whether another prompt has it; as it is only
    // a marker for others, a missing one does not stop the prompt.
    fn queues(&self, held: &mut Option<Flock<File>>) -> bool {
        if held.is_some() {
            return false;
        }

        match self.wait_lock() {
            Lock::Held(lock) => {
                *held = Some(lock);
                false
            }
            Lock::Busy => true,
            Lock::Unavailable => false,
        }
    }

    // A process that asks again at once would otherwise always take the pane before those that queue.
    // Whether it slept, so that the requester may have left.
    fn yield_turn(&self) -> bool {
        let last = *self
            .last_shown
            .lock()
            .expect("nothing panics holding the time of the last prompt");

        let left = last.map_or(Duration::ZERO, |last| TURN.saturating_sub(last.elapsed()));

        thread::sleep(left);

        !left.is_zero()
    }

    // The meta session may end or start again while the question is open, so its file is read anew.
    fn look(&self) -> Look {
        Look {
            own: self.pane_clients(),
            meta: self.displayed().and_then(|meta| {
                meta.map(|meta| {
                    let clients = meta.pane_clients().ok_or(Unclear)?;

                    Ok((meta, clients))
                })
                .transpose()
            }),
        }
    }

    // `None` when tmux could not show the question to a client that is still attached.
    fn show_on(
        &self,
        target: &Self,
        client: &Client,
        view: Option<&Self>,
        locks: (Flock<File>, Option<Lock>),
        seen: &mut Seen,
        asked: &Asked,
    ) -> Option<Outcome> {
        let question = encode(
            asked.kind,
            seconds_left(asked.deadline),
            asked.options,
            asked.text,
            &self.context(),
            asked.cells,
        )?;
        let socket = self.dir.join(format!("{}.sock", process::id()));
        let mut shown = Shown {
            terminal: target,
            client,
            view,
            socket: &socket,
            session: None,
            borrowed: false,
            guests: Vec::new(),
            stray_keys: false,
            unclear: false,
        };
        let Some(stream) = shown.open() else {
            return match shown.place() {
                Some(Place::OnPrompt | Place::Shared | Place::Elsewhere) => None,
                Some(Place::Detached) => Some(Outcome::Moved),
                // The meta session has ended, unlike the own one, without which nobody asks.
                None => target.socket.is_some().then_some(Outcome::Moved),
            };
        };
        let mut exchange = Exchange::new(stream, REPLY_LIMIT + asked.cells.len());
        let outcome = self.await_answer(&mut shown, &mut exchange, &question, seen, asked);

        // The prompt program waits for this close, so its session outlives the switch back.
        drop(shown);
        drop(locks);
        *self
            .last_shown
            .lock()
            .expect("nothing panics holding the time of the last prompt") = Some(Instant::now());
        drop(exchange);

        Some(outcome)
    }

    fn await_answer(
        &self,
        shown: &mut Shown,
        exchange: &mut Exchange,
        question: &[u8],
        seen: &mut Seen,
        asked: &Asked,
    ) -> Outcome {
        let guard = asked.deadline + Duration::from_secs(10) + TMUX_TIMEOUT;
        let mut heard = match exchange.send(question, guard) {
            Some(()) => Heard::Nothing,
            None => Heard::Closed,
        };

        seen.on_screen |= matches!(heard, Heard::Nothing);

        loop {
            match heard {
                Heard::Reply(reply) if reply == EXPIRED => {
                    return shown.ran_out();
                }
                Heard::Reply(reply) => {
                    let stays = self.stays(shown, seen) == Some(true);

                    return if stays || shown.is_denial(&reply) {
                        Outcome::Answered(reply)
                    } else {
                        Outcome::Moved
                    };
                }
                Heard::Closed => {
                    return match shown.place() {
                        Some(Place::Detached) | None => Outcome::Moved,
                        Some(Place::OnPrompt | Place::Shared | Place::Elsewhere) => {
                            Outcome::Answered(String::new())
                        }
                    };
                }
                Heard::Nothing if Instant::now() >= guard => return shown.ran_out(),
                Heard::Nothing => {}
            }

            heard = exchange.hear(guard.min(Instant::now() + CHECK_EVERY));

            if !matches!(heard, Heard::Nothing) {
                continue;
            }

            if !(asked.alive)() {
                shown.place();

                return Outcome::Unanswered(Answer::Refused);
            }

            // The program ends by itself soon, and a new showing would have too little time left.
            if asked.deadline.saturating_duration_since(Instant::now()) < LEAST_LEFT {
                continue;
            }

            if self.stays(shown, seen) == Some(false) {
                return shown.take_down(exchange);
            }
        }
    }

    // Whether the question is still shown to its client alone, no newer one is there and no other
    // prompt can cover it. `None` when tmux failed.
    fn stays(&self, shown: &mut Shown, seen: &mut Seen) -> Option<bool> {
        let look = self.look();
        let own_pane = shown.terminal.socket.is_none();

        seen.note(look.clients());
        shown.unclear = true;

        let newer_own = look.own.as_ref().is_some_and(|own| seen.newest_in(own));
        let newer_meta = look
            .meta()
            .is_some_and(|(_, clients)| seen.newest_in(clients));
        // Not when the meta session started after the question was shown.
        let locked = look
            .view(shown.terminal)
            .is_none_or(|meta| shown.view.is_some_and(|view| view.is(meta)));

        // The meta session's view passes keys on to the child's own pane.
        shown.stray_keys |= newer_meta && own_pane;

        let place = shown.place()?;

        seen.note(shown.guests.iter());
        shown.unclear = look.meta.is_err() || (own_pane && look.own.is_none());

        let stays = matches!(place, Place::OnPrompt)
            && !shown.stray_keys
            && !newer_own
            && !newer_meta
            && locked;

        (!stays || !shown.unclear).then_some(stays)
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
    use std::sync::Mutex;

    use nix::errno::Errno;
    use nix::fcntl::{Flock, FlockArg};
    use nix::sys::stat::Mode;
    use nix::unistd::mkfifo;
    use test_support::{Tmux, Zenity, wait_until};

    use super::*;
    use crate::prompt::Prompt;
    use crate::prompt::tests::assert_left;
    use crate::terminal::display::{CLIENT_FILTER, CLIENT_FORMAT};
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

    const LIST: [&str; 5] = ["list-clients", "-f", CLIENT_FILTER, "-F", CLIENT_FORMAT];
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
                    "-f",
                    CLIENT_FILTER,
                    "-F",
                    CLIENT_FORMAT
                ],
                vec!["capture-pane", "-p", "-t", "%3", "-S", "-500"],
                vec![
                    "-N",
                    "new-session",
                    "-d",
                    "-P",
                    "-F",
                    "#{session_id}",
                    "-e",
                    "LD_LIBRARY_PATH=",
                    "-e",
                    "LD_PRELOAD=",
                    "-e",
                    "LD_AUDIT=",
                    "--",
                    exe.to_str().unwrap(),
                    "prompt",
                    socket.to_str().unwrap(),
                ],
                vec!["switch-client", "-c", "/dev/pts/9", "-t", "$1"],
                vec![
                    "list-clients",
                    "-t",
                    "%3",
                    "-f",
                    CLIENT_FILTER,
                    "-F",
                    CLIENT_FORMAT
                ],
                LIST.to_vec(),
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

    // The lock is held before the prompt starts, so a prompt that has looked for clients queues.
    fn queued(tmux: &Tmux) -> bool {
        wait_until(|| !tmux.calls().is_empty(), 10)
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
                assert!(queued(&tmux));
                thread::sleep(Duration::from_millis(1500));
                tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);
                drop(held);
                tmux.answer("allow")
            });

            (prompt.ask(&[], "run?", &alive), program.join().unwrap())
        });
        let left: u32 = question[1].parse().unwrap();

        assert_eq!(answer, Answer::Allowed);
        assert!(checks.get() > 0);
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
        assert_eq!(tmux.showings(), 0);
        assert!(z.args().is_empty());
        assert!(!prompt.is_open());

        drop(held);

        // Free 1.5 seconds before the floor at 5 seconds, but the client list arrives after it.
        let (prompt, tmux, z, socket) = setup("locked-late", 10);
        let held = hold(&socket, &tmux);
        let clients = tmux.path().with_file_name("list-clients.out");
        let pipe = clients.with_extension("pipe");

        mkfifo(&pipe, Mode::from_bits_truncate(0o600)).unwrap();

        let start = Instant::now();
        let answer = thread::scope(|s| {
            s.spawn(|| {
                let mut writer = None;

                assert!(queued(&tmux));
                thread::sleep(
                    (start + Duration::from_millis(3500)).saturating_duration_since(Instant::now()),
                );
                fs::rename(&pipe, &clients).unwrap();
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
                writer.unwrap().write_all(b"1 1 9 $0 /dev/pts/9\n").unwrap();
            });

            prompt.ask(&[], "run?", &|| true)
        });

        assert_eq!(answer, Answer::Refused);
        assert_eq!(tmux.showings(), 0);
        assert!(z.args().is_empty());
    }

    #[test]
    fn terminal_refuses_a_queued_prompt_whose_requester_left() {
        let (prompt, tmux, z, socket) = setup("requester-left", 10);
        let _held = hold(&socket, &tmux);
        let checks = Cell::new(0);
        let alive = || {
            checks.set(checks.get() + 1);
            false
        };

        assert_eq!(prompt.ask(&[], "run?", &alive), Answer::Refused);
        assert_eq!(checks.get(), 1);
        assert_eq!(tmux.showings(), 0);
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

        tmux.set("new-session", "", 1);

        let answer = thread::scope(|s| {
            s.spawn(|| {
                assert!(queued(&tmux));
                thread::sleep(Duration::from_millis(1500));
                tmux.set("list-clients", "1 1 9 $0 /dev/pts/9\n", 0);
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
        // 10 seconds less the 1.5 waited and up to a second until the prompt looked again.
        assert!((1..=8).contains(&timeout), "{timeout}");
    }

    #[test]
    fn a_probe_on_the_pane_lock_makes_no_prompt_busy() {
        let (prompt, tmux, z, socket) = without_client("probed", 2);

        fs::DirBuilder::new()
            .mode(0o700)
            .create(socket.parent().unwrap())
            .unwrap();

        let _probe = Flock::lock(
            File::create(socket.with_file_name("77.3.lock")).unwrap(),
            FlockArg::LockSharedNonblock,
        )
        .unwrap();

        assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::NoTerminal);
        assert_eq!(tmux.showings(), 0);
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_probe_on_the_pane_lock_delays_the_prompt_but_never_refuses_it() {
        let (prompt, tmux, z, socket) = setup("probe-delays", 10);

        fs::DirBuilder::new()
            .mode(0o700)
            .create(socket.parent().unwrap())
            .unwrap();

        let probe = Flock::lock(
            File::create(socket.with_file_name("77.3.lock")).unwrap(),
            FlockArg::LockSharedNonblock,
        )
        .unwrap();
        let (answer, _) = asked(
            &prompt,
            || {
                assert!(queued(&tmux));
                thread::sleep(Duration::from_millis(500));
                assert_eq!(tmux.showings(), 0);
                drop(probe);
                tmux.answer("allow")
            },
            &|| true,
        );

        assert_eq!(answer, Answer::Allowed);
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_process_that_asks_again_at_once_lets_a_queued_prompt_go_first() {
        let (first, tmux, z, _) = setup("turn", 30);
        let second = beside(&first, &z);
        let texts = thread::scope(|s| {
            s.spawn(|| {
                for text in ["one", "two"] {
                    assert_eq!(first.ask(&[], text, &|| true), Answer::Allowed);
                }
            });

            let (mut stream, question) = tmux.question();
            let queued = s.spawn(|| second.ask(&[], "queued", &|| true));
            let looks = || {
                tmux.calls()
                    .iter()
                    .filter(|call| call[..2] == ["list-clients", "-t"])
                    .count()
            };

            assert!(wait_until(|| second.is_open(), 10));

            // Those of the queued prompt too, which looks about as often as the open one.
            let before = looks();

            assert!(wait_until(|| looks() >= before + 4, 10));
            stream.write_all(b"allow\n").unwrap();

            let mut texts = vec![question[4].clone()];

            for showing in 2..=3 {
                assert!(shown(&tmux, showing));
                texts.push(tmux.answer("allow")[4].clone());
            }

            assert_eq!(queued.join().unwrap(), Answer::Allowed);

            texts
        });

        assert_eq!(texts, ["one", "queued", "two"]);
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_prompt_whose_requester_leaves_while_it_yields_its_turn_is_not_shown() {
        let (prompt, tmux, z, _) = setup("turn-left", 20);

        assert_eq!(
            asked(&prompt, || tmux.answer("allow"), &|| true).0,
            Answer::Allowed
        );
        assert_eq!(prompt.ask(&[], "again?", &|| false), Answer::Refused);
        assert_eq!(tmux.showings(), 1);
        assert!(z.args().is_empty());
    }

    const OLD: &str = "1 1 9 $0 /dev/pts/9\n";
    // Created long after any run of the tests, as a client that attaches while the prompt is open.
    const NEW: &str = "1 9999999999 7 $0 /dev/pts/7\n";

    fn shown(tmux: &Tmux, count: usize) -> bool {
        wait_until(|| tmux.showings() == count, 10)
    }

    fn switched_to(tmux: &Tmux) -> Vec<String> {
        tmux.calls()
            .into_iter()
            .filter(|call| call[0] == "switch-client" && call[4] == "$1")
            .map(|call| call[2].clone())
            .collect()
    }

    /// Asks while `user` plays the clients and the prompt programs.
    fn asked<T: Send>(
        prompt: &Prompt,
        user: impl FnOnce() -> T + Send,
        alive: &dyn Fn() -> bool,
    ) -> (Answer, T) {
        thread::scope(|s| {
            let user = s.spawn(user);

            (prompt.ask(&[], "run?", alive), user.join().unwrap())
        })
    }

    fn without_client(name: &str, timeout: u32) -> (Prompt, Tmux, Zenity, PathBuf) {
        let (prompt, tmux, z, socket) = setup(name, timeout);

        tmux.set("list-clients", "", 0);

        (prompt, tmux, z, socket)
    }

    #[test]
    fn a_prompt_without_a_client_waits_for_one() {
        let (prompt, tmux, z, socket) = without_client("attach", 10);
        let wait_lock = socket.with_file_name("77.3.wait.lock");
        let (answer, question) = asked(
            &prompt,
            || {
                assert!(queued(&tmux));
                assert!(lock(&socket).is_ok());
                assert!(wait_until(|| locked(&wait_lock), 10));
                thread::sleep(Duration::from_millis(1500));
                assert_eq!(tmux.showings(), 0);
                tmux.set("list-clients", NEW, 0);
                tmux.answer("allow")
            },
            &|| true,
        );
        let left: u32 = question[1].parse().unwrap();

        assert_eq!(answer, Answer::Allowed);
        assert!((4..=9).contains(&left), "{left}");
        assert_eq!(switched_to(&tmux), ["/dev/pts/7"]);
        assert!(!locked(&wait_lock));
        assert!(z.args().is_empty());
    }

    fn locked(path: &Path) -> bool {
        File::open(path).is_ok_and(|file| Flock::lock(file, FlockArg::LockSharedNonblock).is_err())
    }

    // As the host command broker and the SSH filter of one session.
    fn beside(first: &Prompt, z: &Zenity) -> Prompt {
        let mut second = Prompt::new(z.path(), 30);
        let terminal = first.terminal.as_ref().unwrap();

        second.terminal = Some(Terminal {
            tmux: terminal.tmux.clone(),
            socket: None,
            server: terminal.server.clone(),
            pane: terminal.pane.clone(),
            dir: terminal.dir.clone(),
            display: None,
            origin: None,
            last_shown: Mutex::default(),
        });

        second
    }

    #[test]
    fn two_prompts_without_a_client_are_shown_in_turn_once_one_attaches() {
        let (first, tmux, z, socket) = without_client("two-askers", 30);
        let wait_lock = socket.with_file_name("77.3.wait.lock");
        let second = beside(&first, &z);
        let answers = thread::scope(|s| {
            let asked =
                [&first, &second].map(|prompt| s.spawn(|| prompt.ask(&[], "run?", &|| true)));

            assert!(wait_until(|| first.is_open() && second.is_open(), 10));
            thread::sleep(Duration::from_millis(1500));
            assert!(locked(&wait_lock));
            tmux.set("list-clients", NEW, 0);

            for showing in 1..=2 {
                assert!(shown(&tmux, showing));
                tmux.answer("allow");
            }

            asked.map(|prompt| prompt.join().unwrap())
        });

        assert_eq!(answers, [Answer::Allowed, Answer::Allowed]);
        assert_eq!(tmux.showings(), 2);
        assert!(!locked(&wait_lock));
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_prompt_nobody_attaches_for_is_no_denial() {
        let (prompt, tmux, z, _) = without_client("expired", 2);

        assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::NoTerminal);
        assert_eq!(
            prompt.pick(&[], "start?", &ROWS, &|| true),
            Err(Answer::NoTerminal)
        );
        assert_eq!(tmux.showings(), 0);
        assert!(z.args().is_empty());
        assert!(!prompt.is_open());
    }

    #[test]
    fn a_prompt_whose_first_client_comes_too_late_is_no_denial() {
        let (prompt, tmux, z, _) = without_client("too-late", 2);
        // First called between the first look and the last one.
        let alive = || {
            tmux.set("list-clients", NEW, 0);
            true
        };

        assert_eq!(prompt.ask(&[], "run?", &alive), Answer::NoTerminal);
        assert_eq!(tmux.showings(), 0);
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_prompt_that_waits_for_a_client_ends_with_its_requester() {
        let (prompt, tmux, z, _) = without_client("waiting-left", 60);
        let start = Instant::now();

        assert_eq!(prompt.ask(&[], "run?", &|| false), Answer::Refused);
        assert!(start.elapsed() < Duration::from_secs(20));
        assert_eq!(tmux.showings(), 0);
        assert!(z.args().is_empty());
    }

    #[test]
    fn an_open_prompt_ends_with_its_requester() {
        let (prompt, tmux, z, socket) = setup("open-left", 60);
        let start = Instant::now();
        let (answer, mut stream) = asked(&prompt, || tmux.question().0, &|| false);
        let calls = tmux.calls();

        assert_eq!(answer, Answer::Refused);
        assert!(start.elapsed() < Duration::from_secs(20));
        assert_eq!(stream.read(&mut [0]).unwrap(), 0);
        assert_eq!(calls[calls.len() - 2..], [BACK.to_vec(), KILL.to_vec()]);
        assert!(lock(&socket).is_ok());
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_prompt_whose_client_leaves_waits_and_shows_again() {
        let (prompt, tmux, z, socket) = setup("leaves", 20);
        let (answer, (first, second)) = asked(
            &prompt,
            || {
                let (mut stream, first) = tmux.question();

                tmux.set("list-clients", "", 0);
                assert_eq!(stream.read(&mut [0]).unwrap(), 0);
                drop(stream);
                assert!(wait_until(|| lock(&socket).is_ok(), 10));
                thread::sleep(Duration::from_millis(1500));
                tmux.set("list-clients", NEW, 0);
                assert!(shown(&tmux, 2));

                (first, tmux.answer("allow"))
            },
            &|| true,
        );
        let left = |question: &[String]| question[1].parse::<u32>().unwrap();

        assert_eq!(answer, Answer::Allowed);
        assert!(left(&second) < left(&first), "{first:?} {second:?}");
        assert_eq!(switched_to(&tmux), ["/dev/pts/9", "/dev/pts/7"]);
        // The client that left is not switched back.
        assert!(!tmux.calls().iter().any(|call| call[..] == BACK));
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_prompt_whose_client_leaves_too_late_is_no_denial() {
        let (prompt, tmux, z, _) = setup("leaves-late", 8);
        let (answer, ()) = asked(
            &prompt,
            || {
                let (mut stream, _) = tmux.question();

                thread::sleep(Duration::from_millis(4500));
                tmux.set("list-clients", "", 0);
                assert_eq!(stream.read(&mut [0]).unwrap(), 0);
            },
            &|| true,
        );

        assert_eq!(answer, Answer::NoTerminal);
        assert_eq!(tmux.showings(), 1);
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_prompt_that_moves_too_late_to_another_client_ran_out_of_time() {
        let (prompt, tmux, z, _) = setup("moves-late", 8);
        let start = Instant::now();
        let (answer, ()) = asked(
            &prompt,
            || {
                let (mut stream, _) = tmux.question();

                thread::sleep(Duration::from_millis(4000).saturating_sub(start.elapsed()));
                tmux.set("list-clients", &format!("{OLD}{NEW}"), 0);
                assert_eq!(stream.read(&mut [0]).unwrap(), 0);
                // The program closes its end when less than two seconds are left.
                thread::sleep(Duration::from_millis(6500).saturating_sub(start.elapsed()));
            },
            &|| true,
        );

        assert_eq!(answer, Answer::Denied);
        assert_eq!(tmux.showings(), 1);
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_prompt_moves_once_to_a_client_that_attaches() {
        let (prompt, tmux, z, _) = setup("second-client", 20);
        let (answer, ()) = asked(
            &prompt,
            || {
                let (mut stream, _) = tmux.question();

                tmux.set("list-clients", &format!("{OLD}{NEW}"), 0);
                assert_eq!(stream.read(&mut [0]).unwrap(), 0);
                drop(stream);
                assert!(shown(&tmux, 2));

                let (mut stream, _) = tmux.question();

                // The first client is the more active one now, which changes nothing.
                tmux.set("list-clients", &format!("9{OLD}{NEW}"), 0);
                thread::sleep(Duration::from_millis(3500));
                assert_eq!(tmux.showings(), 2);
                stream.write_all(b"allow\n").unwrap();
            },
            &|| true,
        );

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(switched_to(&tmux), ["/dev/pts/9", "/dev/pts/7"]);
        assert!(tmux.calls().iter().any(|call| call[..] == BACK));
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_prompt_stays_when_another_prompt_gives_an_older_client_back() {
        let (prompt, tmux, _, _) = setup("given-back", 20);
        let (answer, ()) = asked(
            &prompt,
            || {
                let (mut stream, _) = tmux.question();

                tmux.set("list-clients", &format!("{OLD}5 2 8 $0 /dev/pts/8\n"), 0);
                thread::sleep(Duration::from_millis(2500));
                stream.write_all(b"allow\n").unwrap();
            },
            &|| true,
        );

        assert_eq!(answer, Answer::Allowed);
        assert_eq!(tmux.showings(), 1);
    }

    // The program answers while the prompt is taken down, before it reads the end of the stream.
    fn answered_while_moving(
        name: &str,
        clients: &str,
        reply: &str,
        then: &str,
    ) -> (Answer, usize) {
        let (prompt, tmux, z, _) = setup(name, 20);
        let (answer, ()) = asked(
            &prompt,
            || {
                let (mut stream, _) = tmux.question();

                tmux.set("list-clients", clients, 0);
                assert_eq!(stream.read(&mut [0]).unwrap(), 0);
                stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
                drop(stream);

                if !then.is_empty() {
                    assert!(shown(&tmux, 2));
                    tmux.answer(then);
                }
            },
            &|| true,
        );

        assert!(z.args().is_empty());

        (answer, tmux.showings())
    }

    #[test]
    fn a_denial_given_while_the_prompt_moves_counts() {
        assert_eq!(
            answered_while_moving("moving-deny", NEW, "deny", ""),
            (Answer::Denied, 1)
        );
    }

    #[test]
    fn an_approval_given_while_the_prompt_moves_is_asked_again() {
        assert_eq!(
            answered_while_moving("moving-allow", NEW, "allow", "deny"),
            (Answer::Denied, 2)
        );
    }

    #[test]
    fn a_denial_a_guest_may_have_given_while_the_prompt_moves_is_asked_again() {
        let clients = format!("{OLD}{}", NEW.replace("$0", "$1"));

        assert_eq!(
            answered_while_moving("moving-guest", &clients, "deny", "allow"),
            (Answer::Allowed, 2)
        );
    }

    #[test]
    fn a_prompt_with_little_time_left_stays_and_ends_by_itself() {
        for (name, clients, status, expected) in [
            ("late-gone", String::new(), 0, Answer::NoTerminal),
            ("late-joined", format!("{OLD}{NEW}"), 0, Answer::Denied),
            ("late-failed", String::new(), 1, Answer::Denied),
        ] {
            let (prompt, tmux, z, _) = setup(name, 5);
            let start = Instant::now();
            let (answer, ()) = asked(
                &prompt,
                || {
                    let (mut stream, _) = tmux.question();

                    thread::sleep(Duration::from_millis(3300).saturating_sub(start.elapsed()));
                    tmux.set("list-clients", &clients, status);
                    stream
                        .set_read_timeout(Some(Duration::from_millis(1300)))
                        .unwrap();
                    assert_eq!(
                        stream.read(&mut [0]).unwrap_err().kind(),
                        io::ErrorKind::WouldBlock
                    );
                    stream.write_all(format!("{EXPIRED}\n").as_bytes()).unwrap();
                },
                &|| true,
            );

            assert_eq!(answer, expected, "{name}");
            assert_eq!(tmux.showings(), 1);
            assert!(z.args().is_empty());
        }
    }

    #[test]
    fn a_guest_goes_back_when_the_requester_leaves() {
        let (prompt, tmux, z, _) = setup("guest-left", 20);
        let guest_back = ["switch-client", "-c", "/dev/pts/7", "-t", "$0"];
        // The guest joins after the last look at the clients.
        let alive = || {
            tmux.set(
                "list-clients",
                &format!("{OLD}{}", NEW.replace("$0", "$1")),
                0,
            );
            false
        };
        let (answer, _) = asked(&prompt, || tmux.question(), &alive);
        let calls = tmux.calls();

        assert_eq!(answer, Answer::Refused);
        assert_eq!(
            calls[calls.len() - 3..],
            [BACK.to_vec(), guest_back.to_vec(), KILL.to_vec()]
        );
        assert!(z.args().is_empty());
    }

    #[test]
    fn a_reply_counts_only_from_the_client_the_prompt_was_shown_on() {
        for (name, clients, reply, then, expected) in [
            (
                "replaced",
                NEW.replace("$0", "$1"),
                "allow",
                "deny",
                Answer::Denied,
            ),
            (
                "joined",
                format!("{OLD}{}", NEW.replace("$0", "$1")),
                "allow",
                "deny",
                Answer::Denied,
            ),
            (
                "joined-deny",
                format!("{OLD}{}", NEW.replace("$0", "$1")),
                "deny",
                "allow",
                Answer::Allowed,
            ),
            (
                "same-name",
                "1 9999999999 7 $1 /dev/pts/9\n".into(),
                "allow",
                "deny",
                Answer::Denied,
            ),
        ] {
            let (prompt, tmux, z, _) = setup(name, 20);
            let (answer, ()) = asked(
                &prompt,
                || {
                    let (mut stream, _) = tmux.question();

                    // Another client on the prompt session itself, in the moment before the answer.
                    tmux.set("list-clients", &clients, 0);
                    stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
                    assert!(shown(&tmux, 2));
                    tmux.answer(then);
                },
                &|| true,
            );

            assert_eq!(answer, expected, "{name}");

            // The end of the prompt session could detach a client that is still on it.
            if name.starts_with("joined") {
                let guest_back = ["switch-client", "-c", "/dev/pts/7", "-t", "$0"];

                assert!(tmux.calls().iter().any(|call| call[..] == guest_back));
            }

            assert!(z.args().is_empty());
        }
    }

    #[test]
    fn a_client_that_leaves_before_the_switch_brings_no_dialog() {
        let (prompt, tmux, z, _) = setup("left-early", 4);
        let clients = tmux.path().with_file_name("list-clients.out");

        // The list is empty from the second look on.
        fs::remove_file(&clients).unwrap();
        mkfifo(&clients, Mode::from_bits_truncate(0o600)).unwrap();
        tmux.set("switch-client", "", 1);

        let (answer, ()) = asked(
            &prompt,
            || {
                fs::write(&clients, OLD).unwrap();
                fs::remove_file(&clients).unwrap();
                fs::write(&clients, "").unwrap();
            },
            &|| true,
        );

        assert_eq!(answer, Answer::NoTerminal);
        assert_eq!(tmux.showings(), 1);
        assert!(z.args().is_empty());
    }

    #[test]
    fn terminal_shows_zenity_when_new_session_fails() {
        let (prompt, tmux, z, socket) = setup("no-session", 5);

        tmux.set("new-session", "", 1);

        assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::Allowed);
        assert_eq!(z.prompts(), ["run?"]);
        assert_eq!(tmux.calls()[3..], [LIST]);
        assert!(!socket.exists());
    }

    #[test]
    fn terminal_shows_zenity_and_kills_the_session_when_switch_client_fails() {
        let (prompt, tmux, z, socket) = setup("no-switch", 5);

        tmux.set("switch-client", "", 1);

        assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::Allowed);
        assert_eq!(z.prompts(), ["run?"]);
        assert_eq!(tmux.calls()[4..], [LIST.to_vec(), KILL.to_vec()]);
        assert!(!socket.exists());
    }

    #[test]
    fn terminal_shows_zenity_and_kills_the_session_without_a_connection() {
        let (prompt, tmux, z, socket) = setup("no-connection", 5);

        assert_eq!(prompt.ask(&[], "run?", &|| true), Answer::Allowed);
        assert_eq!(z.prompts(), ["run?"]);
        assert_eq!(
            tmux.calls()[4..],
            [LIST.to_vec(), BACK.to_vec(), KILL.to_vec()]
        );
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
            let program = s.spawn(|| {
                let stream = tmux.connect();

                tmux.set(
                    "list-clients",
                    &format!("{OLD}{}", NEW.replace("$0", "$1")),
                    0,
                );

                stream
            });
            let answer = prompt.pick(&[], "start?", &ROWS, &|| true);

            drop(program.join().unwrap());

            answer
        });

        assert_eq!(answer, Err(Answer::Denied));
        assert!(z.args().is_empty());
        assert_eq!(
            tmux.calls()[4..],
            [
                LIST.to_vec(),
                BACK.to_vec(),
                vec!["switch-client", "-c", "/dev/pts/7", "-t", "$0"],
                KILL.to_vec()
            ]
        );
        assert!(!prompt.is_open());
    }

    #[test]
    fn a_silent_program_whose_client_has_gone_is_no_denial() {
        let (prompt, tmux, z, _) = setup("silent-gone", 0);
        let (answer, _stream) = asked(
            &prompt,
            || {
                let stream = tmux.connect();

                tmux.set("list-clients", "", 0);
                stream
            },
            &|| true,
        );

        assert_eq!(answer, Answer::NoTerminal);
        assert!(z.args().is_empty());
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
