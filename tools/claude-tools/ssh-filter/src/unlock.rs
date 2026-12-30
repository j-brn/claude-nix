//! The wait for an unlocked key agent: a listing without keys starts the unlock program, or shows
//! the unlock screen, and is answered when keys appear or the wait ends.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::MutexGuard;
use std::time::{Duration, Instant, UNIX_EPOCH};
use std::{env, io, thread};

use host_prompt::{
    Silence, Snapshot, UNLOCK_TITLE, UnlockExit, Unlocking as Outcome, read_phrase, try_unlock,
};
use host_service::{Server, boottime, close_inherited, gone};
use nix::unistd::setsid;

use crate::filter::{Decision, Filter, forward};
use crate::peer;
use crate::unlocking::Unlocking;

const IDENTITIES_ANSWER: u8 = 12;
const NO_IDENTITIES: &[u8] = b"\x00\x00\x00\x05\x0c\x00\x00\x00\x00";
const UNLOCK_POLL: Duration = Duration::from_secs(1);
// How many listings after a success of the unlock program show that it loaded no key.
const EMPTY_POLLS: usize = 2;
// Without PATH and the like, which can name a directory that a jail can write to.
const UNLOCK_ENV: [&str; 12] = [
    "HOME",
    "USER",
    "LANG",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "GNUPGHOME",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
];

/// The unlock screen, for a session that has a phrase file.
pub(crate) struct Screen {
    pub(crate) phrase: PathBuf,
    pub(crate) silence: Silence,
}

// What a wait asks with.
struct Question {
    program: &'static Path,
    screen: &'static Screen,
    phrase: String,
    text: String,
    deadline: Duration,
    // Taken when the wait began, so that a later unlock shows.
    began: Snapshot,
}

impl Filter {
    /// The answer to the key listing `body`, and the deadline of its wait when the session's unlock
    /// screen could show in it. While the user is away it is that of the upstream, without a wait.
    pub(crate) fn identities(
        &'static self,
        conn: &UnixStream,
        body: &[u8],
    ) -> (Vec<u8>, Option<Duration>) {
        let reply = self.list(body);
        let Some(program) = self.unlock.as_ref().filter(|_| !self.is_away()) else {
            return (reply, None);
        };

        if reply != NO_IDENTITIES {
            return if has_keys(&reply) {
                self.pass_keys(conn, body, reply)
            } else {
                (reply, None)
            };
        }

        let screen = self.screen.as_ref().filter(|_| self.prompt.has_terminal());

        if screen.is_some_and(|screen| screen.silence.is_silent()) {
            return (reply, None);
        }

        let screen = screen.map(|screen| (screen, read_phrase(&screen.phrase)));
        let shows = matches!(screen, Some((_, Ok(_))));
        let joined = self.unlocking().join(boottime(), self.unlock_timeout);
        let Some((deadline, first)) = joined else {
            return (reply, None);
        };

        if first {
            match screen {
                Some((screen, Ok(phrase))) => {
                    self.start_asking(conn, program, screen, phrase, deadline);
                }
                Some((screen, Err(e))) => {
                    complain(
                        &format!("no unlock screen: {}", screen.phrase.display()),
                        &e,
                    );
                    self.launch(program, self.unlock_timeout);
                }
                None => self.launch(program, self.unlock_timeout),
            }
        }

        let answer = self.wait(conn, body, deadline);

        self.unlocking().leave(deadline);

        (answer.unwrap_or(reply), shows.then_some(deadline))
    }

    // Keys end the wait. The listing may still be held back by a screen, for as long as a wait.
    fn pass_keys(
        &self,
        conn: &UnixStream,
        body: &[u8],
        reply: Vec<u8>,
    ) -> (Vec<u8>, Option<Duration>) {
        let deadline = boottime() + self.unlock_timeout;
        let shown = {
            let mut unlocking = self.unlocking();

            unlocking.keys_seen();
            unlocking.has_screen()
        };

        if shown {
            (
                self.after_screen(conn, body, reply, deadline),
                Some(deadline),
            )
        } else {
            (reply, None)
        }
    }

    // Holds back the listing `reply` until no unlock screen is up: the signature that follows it
    // would meet the screen and be refused.
    fn after_screen(
        &self,
        conn: &UnixStream,
        body: &[u8],
        reply: Vec<u8>,
        deadline: Duration,
    ) -> Vec<u8> {
        let mut held = false;

        while self.unlocking().has_screen() && !gone(conn) && boottime() < deadline {
            held = true;
            thread::sleep(UNLOCK_POLL);
        }

        // The agent may have got more keys meanwhile.
        if held { self.list(body) } else { reply }
    }

    // On a thread of its own, since the screen can outlive the wait.
    fn start_asking(
        &'static self,
        conn: &UnixStream,
        program: &'static Path,
        screen: &'static Screen,
        phrase: String,
        deadline: Duration,
    ) {
        let sentence = format!(
            "Claude jail {} in {} asks for the SSH keys.",
            self.unit, self.git_root
        );
        let question = Question {
            program,
            screen,
            phrase,
            text: peer::text(&sentence, conn, &self.proc, &self.unit),
            deadline,
            began: screen.silence.snapshot(),
        };
        let started = thread::Builder::new().spawn(move || self.ask_to_unlock(&question));

        if let Err(e) = started {
            self.spawn_failed(&e);
            self.launch(program, self.unlock_timeout);
        }
    }

    // Stays until the wait is over, so that one that all its callers left ends then and not at its
    // deadline.
    fn ask_to_unlock(&self, question: &Question) {
        let deadline = question.deadline;
        let silence = &question.screen.silence;
        let exit = try_unlock(question.program, instant(deadline));
        let mut asks = matches!(exit, UnlockExit::Locked | UnlockExit::Failed(_));

        self.note(
            "unlock",
            "-",
            "-",
            if exit == UnlockExit::NotStarted {
                Decision::SpawnFailed
            } else {
                Decision::Launched
            },
        );

        if exit == UnlockExit::Unlocked {
            self.unlocking().open(deadline);
        }

        while self.goes_on(deadline) {
            // Another helper of the session may have got the denial.
            if silence.is_silent() {
                self.unlocking().end(deadline);
                return;
            }

            // Another screen or F7 may have unlocked the vault.
            if asks && silence.unlocked_since(&question.began) {
                self.unlocking().open(deadline);
                asks = false;
            }

            if asks && self.unlocking().begin_screen(deadline, boottime()) {
                match self.show(question) {
                    // Another question is open, and the screen comes once it is answered.
                    Some(Outcome::Refused) => {}
                    Some(Outcome::Unlocked) => {
                        asks = false;
                        report("unlock stamp", silence.note_unlock());
                        self.unlocking().open(deadline);
                    }
                    Some(Outcome::Denied) => return self.deny(question),
                    Some(Outcome::Started) => asks = false,
                    // An unlock elsewhere ends the screen too, and the next round sees it.
                    Some(Outcome::Ended) => asks = silence.unlocked_since(&question.began),
                    None => {
                        if self.goes_on(deadline) {
                            self.launch(question.program, deadline.saturating_sub(boottime()));
                        }

                        return;
                    }
                }
            }

            thread::sleep(UNLOCK_POLL);
        }
    }

    fn show(&self, question: &Question) -> Option<Outcome> {
        let silence = &question.screen.silence;
        let alive = || {
            !silence.is_silent()
                && !silence.unlocked_since(&question.began)
                && self.goes_on(question.deadline)
        };
        let outcome = self.prompt.unlock(
            question.program,
            &question.phrase,
            &[UNLOCK_TITLE],
            &question.text,
            instant(question.deadline),
            &alive,
        );

        self.unlocking()
            .end_screen(outcome, boottime(), self.unlock_timeout);

        outcome
    }

    fn deny(&self, question: &Question) {
        self.note("unlock", "-", "-", Decision::Denied);

        report("unlock denial", question.screen.silence.deny());
        self.unlocking().end(question.deadline);
    }

    fn goes_on(&self, deadline: Duration) -> bool {
        self.end_when_away(deadline);
        self.unlocking().goes_on(deadline, boottime())
    }

    // The user may leave during a wait, and nobody would see its screen then.
    fn end_when_away(&self, deadline: Duration) {
        if self.is_away() {
            self.unlocking().end(deadline);
        }
    }

    fn launch(&self, program: &Path, time: Duration) {
        let mut command = Command::new(program);
        let until = UNIX_EPOCH.elapsed().unwrap_or_default() + time;

        command
            .env_clear()
            .envs(
                UNLOCK_ENV
                    .iter()
                    .filter_map(|name| Some((name, env::var_os(name)?))),
            )
            .env("CLAUDE_UNLOCK_UNTIL", until.as_secs().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .current_dir("/");
        // Its own session, so a program that keeps running does not die with the jail's terminal.
        // SAFETY: the closure runs between fork and exec and only calls setsid and close_range.
        unsafe {
            command.pre_exec(|| {
                setsid()?;
                close_inherited();
                Ok(())
            });
        }

        match command.spawn() {
            Ok(mut child) => {
                self.note("unlock", "-", "-", Decision::Launched);
                // Only reaps the child, so a thread that cannot start costs a zombie, not the
                // connection.
                let _ = thread::Builder::new().spawn(move || child.wait());
            }
            Err(_) => self.note("unlock", "-", "-", Decision::SpawnFailed),
        }
    }

    // Answers only a listing that held its keys over two polls, so a half-filled agent is not
    // answered.
    fn wait(&self, conn: &UnixStream, body: &[u8], deadline: Duration) -> Option<Vec<u8>> {
        let mut last = Vec::new();
        let mut empty = 0;

        while !gone(conn) {
            if boottime() >= deadline {
                let gave_up = self.unlocking().give_up(deadline);

                // Concurrent waiters share one period, so only the one that ends it logs it.
                if gave_up {
                    self.note("unlock", "-", "-", Decision::Deadline);
                }

                return None;
            }

            thread::sleep(UNLOCK_POLL);
            self.end_when_away(deadline);

            // Both read before the listing, which then shows what the agent holds after them.
            let (over, opened) = {
                let unlocking = self.unlocking();

                (unlocking.is_over(deadline), unlocking.is_opened(deadline))
            };
            let reply = self.list(body);

            if reply == last && has_keys(&reply) {
                self.unlocking().keys_seen();
                self.note("unlock", "-", "-", Decision::KeySeen);

                return Some(self.after_screen(conn, body, reply, deadline));
            }

            if over && !has_keys(&reply) {
                return None;
            }

            if opened && !has_keys(&reply) {
                empty += 1;
            }

            if empty == EMPTY_POLLS {
                if self.unlocking().end(deadline) {
                    self.note("unlock", "-", "-", Decision::NoKeys);
                }

                return None;
            }

            last = reply;
        }

        None
    }

    // Lists the keys and records an unlock when they are the first in an agent that held none.
    fn list(&self, body: &[u8]) -> Vec<u8> {
        let silence = self.screen.as_ref().map(|screen| &screen.silence);
        // Taken before the listing, so that a denial during it counts as later.
        let before = silence.map(Silence::snapshot);
        let reply = forward(&self.upstream, body);

        if reply == NO_IDENTITIES {
            self.unlocking().listed_empty(before);
        } else if has_keys(&reply) {
            let empty = self.unlocking().take_empty();

            if let (Some(silence), Some(empty)) = (silence, empty) {
                report("unlock stamp", silence.note_keys(&empty));
            }
        }

        reply
    }

    fn unlocking(&self) -> MutexGuard<'_, Unlocking> {
        self.unlocking.lock().expect("no thread panics holding it")
    }
}

fn has_keys(reply: &[u8]) -> bool {
    reply != NO_IDENTITIES && reply[4] == IDENTITIES_ANSWER
}

fn instant(deadline: Duration) -> Instant {
    Instant::now() + deadline.saturating_sub(boottime())
}

fn report(what: &str, result: io::Result<()>) {
    if let Err(e) = result {
        complain(what, &e);
    }
}

fn complain(what: &str, e: &io::Error) {
    // A closed stderr must not take the filter down with it.
    let _ = writeln!(io::stderr(), "ssh-filter: {what}: {e}");
}
