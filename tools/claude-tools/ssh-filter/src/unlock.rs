//! The wait for an unlocked key agent: a listing without keys starts the unlock program and is
//! answered when keys appear or the wait ends.

use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, UNIX_EPOCH};
use std::{env, thread};

use host_service::{close_inherited, gone};
use nix::unistd::setsid;

use crate::filter::{Decision, Filter, Unlock, boottime, forward};

const IDENTITIES_ANSWER: u8 = 12;
const NO_IDENTITIES: &[u8] = b"\x00\x00\x00\x05\x0c\x00\x00\x00\x00";
const UNLOCK_POLL: Duration = Duration::from_secs(1);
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

impl Filter {
    pub(crate) fn identities(&self, conn: &UnixStream, body: &[u8]) -> Vec<u8> {
        let reply = forward(&self.upstream, body);
        let Some(program) = &self.unlock else {
            return reply;
        };

        if reply != NO_IDENTITIES {
            if has_keys(&reply) {
                self.set_unlock(Unlock::Idle);
            }

            return reply;
        }

        let (deadline, launch) = {
            let mut state = self.unlocking.lock().expect("no thread panics holding it");

            let now = boottime();

            match *state {
                Unlock::GaveUp => return reply,
                // An expired wait that still has callers is joined too, and `wait` ends it at once.
                Unlock::Waiting { deadline, callers } if now < deadline || callers > 0 => {
                    *state = Unlock::Waiting {
                        deadline,
                        callers: callers + 1,
                    };
                    (deadline, false)
                }
                // A wait that all its callers left is still there after its deadline.
                Unlock::Idle | Unlock::Waiting { .. } => {
                    let deadline = now + self.unlock_timeout;

                    *state = Unlock::Waiting {
                        deadline,
                        callers: 1,
                    };
                    (deadline, true)
                }
            }
        };

        if launch {
            self.launch(program);
        }

        let answer = self.wait(conn, body, deadline);

        self.leave(deadline);

        answer.unwrap_or(reply)
    }

    fn launch(&self, program: &Path) {
        let mut command = Command::new(program);
        let until = UNIX_EPOCH.elapsed().unwrap_or_default() + self.unlock_timeout;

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

        while !gone(conn) {
            if boottime() >= deadline {
                let mut state = self.unlocking.lock().expect("no thread panics holding it");

                let gave_up = matches!(*state, Unlock::Waiting { deadline: current, .. } if current == deadline);

                if gave_up {
                    *state = Unlock::GaveUp;
                }

                drop(state);

                // Concurrent waiters share one period, so only the one that ends it logs it.
                if gave_up {
                    self.note("unlock", "-", "-", Decision::Deadline);
                }

                return None;
            }

            thread::sleep(UNLOCK_POLL);

            let reply = forward(&self.upstream, body);

            if reply == last && has_keys(&reply) {
                self.set_unlock(Unlock::Idle);
                self.note("unlock", "-", "-", Decision::KeySeen);

                return Some(reply);
            }

            last = reply;
        }

        None
    }

    // shortcut: a caller that left counts until its next poll, up to a second later; check the
    // connections instead if a listing in that second must start the unlock program.
    fn leave(&self, left: Duration) {
        let mut state = self.unlocking.lock().expect("no thread panics holding it");

        if let Unlock::Waiting { deadline, callers } = &mut *state
            && *deadline == left
        {
            *callers -= 1;
        }
    }

    fn set_unlock(&self, state: Unlock) {
        *self.unlocking.lock().expect("no thread panics holding it") = state;
    }
}

fn has_keys(reply: &[u8]) -> bool {
    reply != NO_IDENTITIES && reply[4] == IDENTITIES_ANSWER
}
