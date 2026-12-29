//! The FIFO through which an approved command says that it waits for the password vault, and the
//! unlock screen it raises.

use std::cell::Cell;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, UNIX_EPOCH};
use std::{fs, io, thread};

use clap::Args;
use clap::builder::{PathBufValueParser, TypedValueParser};
use host_prompt::{Silence, UNLOCK_TITLE, Unlocking, read_phrase};
use host_service::{absolute, json_string, private_dir, spawn, wrap_words};
use nix::fcntl::OFlag;
use nix::sys::stat::Mode;
use nix::unistd::mkfifo;

use crate::broker::Broker;
use crate::request::{HostCommand, WRAP, wrap};

/// The variable that names a command's FIFO to it.
pub(crate) const PIPE_ENV: &str = "CLAUDE_UNLOCK_PIPE";

const SUFFIX: &str = ".unlock";
// `claude-unlock-wait` writes about every 2 s while the vault is locked.
const QUIET: Duration = Duration::from_secs(6);
const TICK: Duration = Duration::from_millis(250);
// What a FIFO holds, so that one read empties it.
const CAPACITY: usize = 65536;

/// What turns the unlock screen on.
#[derive(Args)]
pub(crate) struct UnlockArgs {
    /// The program that unlocks the password vault with the password on its stdin.
    #[arg(long)]
    unlock: Option<PathBuf>,
    /// The file with the phrase that the unlock screen shows; without it there is no such screen.
    #[arg(long, value_name = "FILE", requires = "unlock", value_parser = PathBufValueParser::new().try_map(absolute))]
    unlock_phrase: Option<PathBuf>,
}

/// The unlock screen of one session and the FIFOs of its commands.
pub(crate) struct Unlocks {
    program: PathBuf,
    phrase: PathBuf,
    dir: PathBuf,
    prefix: String,
    silence: Silence,
    // Whether a screen of this broker is open or waits to be shown.
    showing: AtomicBool,
    // The number of the next FIFO, `None` once the broker stops.
    next: Mutex<Option<u64>>,
}

impl Unlocks {
    /// The screen that `args` ask for, or `None` when they do not. Removes what an earlier broker of
    /// `unit` left in the runtime directory `runtime`.
    pub(crate) fn new(args: UnlockArgs, runtime: &Path, unit: &str) -> Option<Self> {
        let unlocks = Self {
            program: args.unlock?,
            phrase: args.unlock_phrase?,
            dir: runtime.join("claude-host-exec"),
            prefix: format!("{unit}."),
            silence: Silence::new(runtime, unit),
            showing: AtomicBool::new(false),
            next: Mutex::new(Some(0)),
        };

        unlocks.sweep();

        Some(unlocks)
    }

    /// Removes every FIFO of the session and makes no more.
    pub(crate) fn close(&self) {
        *self.lock_next() = None;

        self.sweep();
    }

    /// Whether an unlock screen is open, which can outlast the command that raised it.
    pub(crate) fn is_showing(&self) -> bool {
        self.showing.load(Ordering::SeqCst)
    }

    fn lock_next(&self) -> MutexGuard<'_, Option<u64>> {
        self.next
            .lock()
            .expect("nothing panics holding the number of the next FIFO")
    }

    fn sweep(&self) {
        for entry in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = entry.file_name();

            if name
                .to_str()
                .is_some_and(|name| name.starts_with(&self.prefix) && name.ends_with(SUFFIX))
            {
                remove(&entry.path());
            }
        }
    }

    // In a silent session there is only a path, so that the command fails at once when it finds the
    // vault locked.
    fn make(&self) -> io::Result<(Pipe, Option<File>)> {
        if !private_dir(&self.dir) {
            return Err(io::Error::other("no private directory"));
        }

        let mut next = self.lock_next();
        let number = next.ok_or_else(|| io::Error::other("the broker stops"))?;

        *next = Some(number + 1);

        let pipe = Pipe {
            path: self.dir.join(format!("{}{number}{SUFFIX}", self.prefix)),
            ended: Arc::default(),
        };

        if self.silence.is_silent() {
            return Ok((pipe, None));
        }

        // `host_service::listen` has set the umask to 077.
        mkfifo(&pipe.path, Mode::S_IRUSR | Mode::S_IWUSR)?;

        // Also for writing, so that it never reads as closed and no writer waits for a reader.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags((OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW).bits())
            .open(&pipe.path)?;

        Ok((pipe, Some(file)))
    }
}

/// A command's hold on its FIFO. The first one dropped ends the command's request, and each removes
/// what is at the path, where a late writer can leave a regular file.
#[derive(Clone)]
pub(crate) struct Pipe {
    path: PathBuf,
    ended: Arc<AtomicBool>,
}

impl Pipe {
    /// The value of [`PIPE_ENV`].
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::SeqCst);
        remove(&self.path);
    }
}

fn remove(path: &Path) {
    // Usually there is nothing any more, and one that stays reaches nobody.
    let _ = fs::remove_file(path);
}

impl Broker {
    /// A FIFO for the approved `command` in `real` that raises the unlock screen until the time
    /// `until` since the epoch, or `None` when no such screen could show.
    pub(crate) fn unlock_pipe(
        &'static self,
        command: &HostCommand,
        real: &str,
        until: Duration,
    ) -> Option<Pipe> {
        let unlocks = self.unlocks.as_ref()?;

        self.phrase(unlocks)?;

        let made = unlocks.make().and_then(|(pipe, file)| {
            let Some(file) = file else {
                self.note_outcome("silent", &command.cmd);

                return Ok(pipe);
            };
            let listener = Listener {
                broker: self,
                unlocks,
                file,
                path: pipe.path.clone(),
                ended: Arc::clone(&pipe.ended),
                text: self.unlock_text(command, real),
                cmd: command.cmd.clone(),
                until,
                asked: Cell::new(None),
                opened: Cell::new(false),
            };

            spawn(move || listener.run())?;

            Ok(pipe)
        });

        made.inspect_err(|e| self.note("error", &format!("unlock pipe: {e}")))
            .ok()
    }

    // Only what the user approved, as the approval showed it.
    fn unlock_text(&self, command: &HostCommand, real: &str) -> String {
        let sentence = format!(
            "{} waits for the password vault in this command, which you approved:",
            self.name_jail()
        );

        format!(
            "{}\n\n{}\n\ncwd:\n{}",
            wrap_words(&sentence, WRAP),
            wrap(&command.cmd),
            wrap(real)
        )
    }

    fn phrase(&self, unlocks: &Unlocks) -> Option<String> {
        read_phrase(&unlocks.phrase)
            .inspect_err(|e| self.note("error", &format!("unlock phrase: {e}")))
            .ok()
    }

    fn note_outcome(&self, outcome: &str, cmd: &str) {
        self.note("unlock", &format!("{outcome} cmd={}", json_string(cmd)));
    }
}

/// The reader of one command's FIFO.
struct Listener {
    broker: &'static Broker,
    unlocks: &'static Unlocks,
    file: File,
    path: PathBuf,
    ended: Arc<AtomicBool>,
    text: String,
    cmd: String,
    until: Duration,
    // When the command last said that the vault is locked, unless it has found it open since.
    asked: Cell<Option<Instant>>,
    // Whether the command has found the vault open since `run` last looked.
    opened: Cell<bool>,
}

impl Listener {
    fn run(self) {
        // Whether the open request had its screen, and whether an unlock program went on after its
        // screen, so that this request must not start another.
        let (mut answered, mut started) = (false, false);

        loop {
            // Before the read, so that the last one comes after the command's last byte.
            let ended = self.ended.load(Ordering::SeqCst);

            self.hear();

            if ended {
                return;
            }

            if self.opened.take() {
                (answered, started) = (false, false);
            }

            if !self.waits() {
                answered = false;
            } else if !answered && !started {
                match self.raise() {
                    Some(Unlocking::Unlocked) => answered = true,
                    Some(Unlocking::Started) => started = true,
                    Some(Unlocking::Refused) => self.asked.set(None),
                    Some(Unlocking::Denied | Unlocking::Ended) | None => {
                        // With the vault open, the command may go on to wait for another key of it.
                        if !self.opened.get() {
                            return remove(&self.path);
                        }
                    }
                }
            }

            // Also what keeps a command that floods the FIFO from using up a CPU.
            thread::sleep(TICK);
        }
    }

    fn hear(&self) {
        let mut bytes = [0; CAPACITY];
        // Fails when the FIFO is empty.
        let read = (&self.file).read(&mut bytes).unwrap_or(0);
        let bytes = &bytes[..read];

        if bytes.contains(&b'u') {
            self.asked.set(None);
            self.opened.set(true);
            self.note_unlock();
        } else if bytes.contains(&b'l') {
            self.asked.set(Some(Instant::now()));
        }
    }

    fn waits(&self) -> bool {
        self.asked
            .get()
            .is_some_and(|asked| asked.elapsed() < QUIET)
    }

    fn note_unlock(&self) {
        if let Err(e) = self.unlocks.silence.note_unlock() {
            self.broker.note("error", &format!("unlock stamp: {e}"));
        }
    }

    // Asks the user and records the answer. `None` when there is no screen for this command any more.
    fn raise(&self) -> Option<Unlocking> {
        if self.unlocks.silence.is_silent() {
            self.broker.note_outcome("silent", &self.cmd);

            return None;
        }

        let answer = self.ask();
        let outcome = match answer {
            Some(Unlocking::Refused) => return answer,
            Some(Unlocking::Unlocked) => {
                self.note_unlock();
                "unlocked"
            }
            Some(Unlocking::Started) => "started",
            Some(Unlocking::Denied) => {
                if let Err(e) = self.unlocks.silence.deny() {
                    self.broker.note("error", &format!("unlock denial: {e}"));
                }

                "denied"
            }
            Some(Unlocking::Ended) | None => "ended",
        };

        self.broker.note_outcome(outcome, &self.cmd);
        // Nobody reads while a screen that has lost its request stays. After the denial, which would
        // otherwise outlast an unlock that came later.
        self.hear();

        // The denial above also recorded an unlock that `alive` had already seen.
        if answer == Some(Unlocking::Denied) && self.opened.get() {
            self.note_unlock();
        }

        answer
    }

    fn ask(&self) -> Option<Unlocking> {
        // Another screen of the session can be denied while this one waits for its turn.
        let alive = || {
            self.hear();

            self.waits() && !self.ended.load(Ordering::SeqCst) && !self.unlocks.silence.is_silent()
        };

        if !alive() {
            return Some(Unlocking::Refused);
        }

        let phrase = self.broker.phrase(self.unlocks)?;
        // As the command gets it, in whole seconds.
        let left = Duration::from_secs(self.until.as_secs())
            .checked_sub(UNIX_EPOCH.elapsed().unwrap_or_default())?;

        if self.broker.prompt.is_open() || self.unlocks.showing.swap(true, Ordering::SeqCst) {
            return Some(Unlocking::Refused);
        }

        self.broker.note_outcome("shown", &self.cmd);

        let answer = self.broker.prompt.unlock(
            &self.unlocks.program,
            &phrase,
            &[UNLOCK_TITLE],
            &self.text,
            Instant::now() + left,
            &alive,
        );

        self.unlocks.showing.store(false, Ordering::SeqCst);

        answer
    }
}
