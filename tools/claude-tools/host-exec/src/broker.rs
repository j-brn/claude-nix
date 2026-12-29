//! The broker: which requests reach the prompt, what the prompt shows and how the command starts.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};
use std::{env, fs, io};

use host_prompt::{Answer, Prompt};
use host_service::{
    EXIT, NOT_RUN, STDERR, STDOUT, Server, close_inherited, gone, json_string, printable,
    wrap_words,
};
use nix::fcntl::OFlag;
use nix::unistd::{User, fchdir, getuid, setsid};

use crate::job::{Jobs, Programs};
use crate::request::{HostCommand, JobRequest, Refusal, Request, WRAP, parse, valid_reason, wrap};
use crate::unlock::{PIPE_ENV, Pipe, UnlockArgs, Unlocks};
use crate::writable::{Writable, realpath};

const MAX_REQUEST: usize = 4096;
const MAX_CMD: usize = 1000;
const MAX_CWD: usize = 300;

pub(crate) struct Broker {
    pub(crate) unit: String,
    git_root: String,
    root: PathBuf,
    writable: Writable,
    user: String,
    bash: PathBuf,
    pub(crate) prompt: Prompt,
    pub(crate) unlocks: Option<Unlocks>,
    pub(crate) meta: Option<String>,
    pub(crate) jobs: Jobs,
}

/// The program in the jail that a reply goes to; the reply's messages begin with its name.
#[derive(Clone, Copy)]
pub(crate) struct Client<'a> {
    pub(crate) conn: &'a UnixStream,
    name: &'static str,
}

impl Broker {
    pub(crate) fn new(
        prompt: Prompt,
        bash: &Path,
        unit: &OsStr,
        git_root: &Path,
        writable: &[PathBuf],
        meta: Option<String>,
        programs: Programs,
    ) -> io::Result<Self> {
        let cwd = env::current_dir()?;
        let roots: Vec<PathBuf> = [git_root]
            .into_iter()
            .chain(writable.iter().map(PathBuf::as_path))
            .map(|p| cwd.join(p))
            .collect();
        let root = realpath(&cwd.join(git_root));
        let writable = Writable::new(&roots);
        let user = User::from_uid(getuid())
            .ok()
            .flatten()
            .ok_or_else(|| io::Error::other("no passwd entry for this user"))?
            .name;

        Ok(Self {
            unit: unit.to_string_lossy().into_owned(),
            git_root: git_root.to_string_lossy().into_owned(),
            jobs: Jobs::new(programs, &root, writable.safe_env())?,
            root,
            writable,
            user,
            bash: bash.into(),
            prompt,
            unlocks: None,
            meta,
        })
    }

    /// Lets commands raise the unlock screen that `args` ask for, when there is a terminal for it.
    pub(crate) fn with_unlock(mut self, args: UnlockArgs) -> Self {
        self.unlocks = env::var_os("XDG_RUNTIME_DIR")
            .filter(|_| self.prompt.has_terminal())
            .and_then(|runtime| Unlocks::new(args, Path::new(&runtime), &self.unit));
        self
    }

    /// Removes what the commands that still run have in the runtime directory.
    pub(crate) fn close(&self) {
        if let Some(unlocks) = &self.unlocks {
            unlocks.close();
        }
    }

    pub(crate) fn note(&self, kind: &str, detail: &str) {
        // A closed journal pipe must not take the broker down with it.
        let _ = writeln!(io::stdout().lock(), "{} {kind} {detail}", self.unit);
    }

    pub(crate) fn reply(&self, client: Client, message: &str) {
        let message = format!("{}: {message}\n", client.name);

        send(client.conn, STDERR, &message, NOT_RUN);
    }

    /// Ends the request of `client` well, with `text` as its output.
    pub(crate) fn succeed(&self, client: Client, text: &str) {
        send(client.conn, STDOUT, text, 0);
    }

    fn refuse(&self, client: Client, refusal: Refusal) {
        self.reply(client, &refusal.describe(&self.git_root).1);
    }

    pub(crate) fn invalid(&self, client: Client, refusal: Refusal, cmd: &str) {
        let (key, message) = refusal.describe(&self.git_root);
        let head: String = cmd.chars().take(200).collect();

        self.note(
            "invalid",
            &format!("reason={key} cmd={}", json_string(&head)),
        );
        self.reply(client, &message);
    }

    fn answer(&'static self, conn: Arc<UnixStream>) {
        // Taken first, so that the approval and an unlock share one prompt timeout.
        let unlock_until = UNIX_EPOCH.elapsed().unwrap_or_default() + self.prompt.timeout();

        // The timeout covers reading the request only; left on, the watcher's
        // read would time out and kill every command that runs longer.
        if conn
            .set_read_timeout(Some(Duration::from_secs(10)))
            .is_err()
        {
            return;
        }

        let mut line = Vec::new();
        let limit = MAX_REQUEST as u64 + 1;

        if BufReader::new(&*conn)
            .take(limit)
            .read_until(b'\n', &mut line)
            .is_err()
            || conn.set_read_timeout(None).is_err()
        {
            return;
        }

        let request = if line.ends_with(b"\n") && line.len() <= MAX_REQUEST {
            parse(&line)
        } else {
            Err(Refusal::Length)
        };
        let client = Client {
            conn: &conn,
            // As `jail-job` writes it, so its name also stands before the refusal of a line that is
            // too long to parse.
            name: if line.starts_with(b"{\"job\":") {
                "jail-job"
            } else {
                "host-run"
            },
        };

        // Refused before any filesystem access: with a prompt open, replies that
        // differ by cwd would tell the jail which host paths exist, unseen.
        if self.prompt.is_open()
            && !matches!(&request, Ok(Request::Job(job)) if !matches!(job, JobRequest::Start { .. }))
        {
            let (reason, refusal) = self.refusal_while_open();

            self.note("refused", reason);
            return self.refuse(client, refusal);
        }

        let command = match request {
            Ok(Request::Command(command)) => command,
            Ok(Request::Job(job)) => return self.answer_job(client, job),
            Err(refusal) => {
                return self.invalid(client, refusal, &String::from_utf8_lossy(&line));
            }
        };

        if let Some((child, pipe)) = self.start(client, &command, unlock_until) {
            self.stream(conn, child, command.cmd, pipe);
        }
    }

    // An unlock screen can stay after its command, when nothing else shows what is still open.
    fn refusal_while_open(&self) -> (&'static str, Refusal) {
        if self.unlocks.as_ref().is_some_and(Unlocks::is_showing) {
            ("reason=unlock-screen", Refusal::Unlocking)
        } else {
            ("reason=prompt-open", Refusal::Refused)
        }
    }

    fn start(
        &'static self,
        client: Client,
        command: &HostCommand,
        unlock_until: Duration,
    ) -> Option<(Child, Option<Pipe>)> {
        let (dir, real) = self.check(client, command)?;

        if !self.confirm(client, command, &real) {
            return None;
        }

        let pipe = self.unlock_pipe(command, &real, unlock_until);
        let path = pipe.as_ref().map(Pipe::path);
        let child = self.run_bash(client, &command.cmd, &dir, unlock_until, path)?;

        Some((child, pipe))
    }

    /// The directory `command` is to run in and its real path, or `None` when the command is
    /// refused.
    pub(crate) fn check(&self, client: Client, command: &HostCommand) -> Option<(File, String)> {
        let HostCommand { cmd, cwd, reason } = command;
        let refusal = if !printable(cmd.as_bytes()) || !printable(cwd.as_bytes()) {
            Some(Refusal::ControlChar)
        } else if cmd.is_empty() || cmd.len() > MAX_CMD {
            Some(Refusal::Length)
        } else if !valid_reason(reason) {
            Some(Refusal::Reason)
        } else if !cwd.starts_with('/') {
            Some(Refusal::CwdOutside)
        } else {
            None
        };

        if let Some(refusal) = refusal {
            self.invalid(client, refusal, cmd);
            return None;
        }

        let opened = OpenOptions::new()
            .read(true)
            .custom_flags((OFlag::O_PATH | OFlag::O_DIRECTORY).bits())
            .open(cwd);
        let Ok(dir) = opened else {
            self.invalid(client, Refusal::CwdMissing, cmd);
            return None;
        };
        let real = self.check_cwd(client, cmd, &dir)?;

        Some((dir, real))
    }

    fn check_cwd(&self, client: Client, cmd: &str, dir: &File) -> Option<String> {
        let fd = dir.as_raw_fd();
        let real = match fs::read_link(format!("/proc/self/fd/{fd}")) {
            Ok(real) => real,
            Err(e) => {
                self.note(
                    "error",
                    &format!("cwd unreadable: {e} cmd={}", json_string(cmd)),
                );
                self.reply(client, &format!("could not start: {e}"));
                return None;
            }
        };

        if !real.starts_with(&self.root) {
            self.invalid(client, Refusal::CwdOutside, cmd);
            return None;
        }

        // The jail can name a directory with control characters and reach it through an ASCII symlink.
        let Some(real) = real.to_str().filter(|real| printable(real.as_bytes())) else {
            self.invalid(client, Refusal::ControlChar, cmd);
            return None;
        };

        if real.len() > MAX_CWD {
            self.invalid(client, Refusal::CwdLength, cmd);
            return None;
        }

        Some(real.to_owned())
    }

    fn confirm(&self, client: Client, command: &HostCommand, real: &str) -> bool {
        // The jail's values are printable ASCII, so only the broker writes a line break or MARK,
        // and --no-wrap keeps zenity from adding a row of their text without it.
        let writers = match &self.meta {
            Some(_) => "This task's jails",
            None => "The jail",
        };
        let sentence = format!(
            "{} asks to run on the host as {} (sudo = root, no password):",
            self.name_jail(),
            self.user
        );
        let text = format!(
            "{}\n\n{}\n\ncwd:\n{}\n\nUnchecked reason from the session:\n{}\n\n{}",
            wrap_words(&sentence, WRAP),
            wrap(&command.cmd),
            wrap(real),
            wrap(&command.reason),
            self.writable
                .list_after(&format!("{writers} can write to:"))
        );
        let meta = self
            .meta
            .as_ref()
            .map_or_else(String::new, |id| format!("meta={id} "));

        self.decide(client, "Claude host command", &text, &meta, command, real)
    }

    pub(crate) fn name_jail(&self) -> String {
        match &self.meta {
            Some(id) => format!(
                "Claude jail {}, the meta orchestrator of task {id},",
                self.unit
            ),
            None => format!("Claude jail {}", self.unit),
        }
    }

    /// Asks the user `text`, logs the answer to `command` in `real` after `subject`, and tells the
    /// client when it is not a yes.
    pub(crate) fn decide(
        &self,
        client: Client,
        title: &str,
        text: &str,
        subject: &str,
        command: &HostCommand,
        real: &str,
    ) -> bool {
        let conn = client.conn;
        let decision = match self.prompt.ask(
            &[&format!("--title={title}"), "--width=760", "--no-wrap"],
            text,
            &|| !gone(conn),
        ) {
            Answer::Allowed | Answer::Refused if gone(conn) => Err(Refusal::Gone),
            Answer::Allowed => Ok(()),
            Answer::Denied | Answer::Extra => Err(Refusal::Denied),
            Answer::Refused => Err(self.refusal_while_open().1),
            Answer::NoTerminal => Err(Refusal::NoTerminal),
        };
        let kind =
            decision.map_or_else(|refusal| refusal.describe(&self.git_root).0, |()| "allowed");

        self.note(
            kind,
            &format!(
                "{subject}cwd={} cmd={} reason={}",
                json_string(real),
                json_string(&command.cmd),
                json_string(&command.reason)
            ),
        );

        if let Err(refusal) = decision {
            self.refuse(client, refusal);
            return false;
        }

        true
    }

    fn run_bash(
        &self,
        client: Client,
        cmd: &str,
        dir: &File,
        unlock_until: Duration,
        pipe: Option<&Path>,
    ) -> Option<Child> {
        let fd = dir.as_raw_fd();
        let mut command = Command::new(&self.bash);

        command
            .arg("-c")
            .arg(cmd)
            .env_clear()
            .envs(self.writable.safe_env())
            .env("CLAUDE_UNLOCK_UNTIL", unlock_until.as_secs().to_string())
            .envs(pipe.map(|path| (PIPE_ENV, path)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // SAFETY: between fork and exec the closure makes only async-signal-safe, non-allocating
        // calls, and the child inherits the open `fd` from the parent that holds `dir`.
        unsafe {
            command.pre_exec(move || {
                // The child chdirs through its copy of the pinned fd, so it lands
                // in the checked directory even if the path moved.
                fchdir(BorrowedFd::borrow_raw(fd))?;
                setsid()?;

                close_inherited();
                Ok(())
            });
        }

        match command.spawn() {
            Ok(child) => Some(child),
            Err(e) => {
                self.note("exit", &format!("{NOT_RUN} cmd={}", json_string(cmd)));
                self.reply(client, &format!("could not start: {e}"));
                None
            }
        }
    }
}

impl Server for Broker {
    fn handle(&'static self, conn: UnixStream) {
        let conn = Arc::new(conn);

        self.answer(Arc::clone(&conn));
        let _ = conn.shutdown(Shutdown::Write);
    }

    fn overloaded(&self, conn: UnixStream) {
        self.note("refused", "reason=connections");
        // The request is unread, so the reply cannot follow the program that sent it.
        let client = Client {
            conn: &conn,
            name: "host-run",
        };

        self.refuse(client, Refusal::Connections);
    }

    fn spawn_failed(&self, e: &io::Error) {
        self.note("error", &format!("thread: {e}"));
    }
}

fn send(conn: &UnixStream, tag: u8, text: &str, code: i32) {
    let data = [
        frame(tag, text.as_bytes()),
        frame(EXIT, &code.to_be_bytes()),
    ]
    .concat();

    // A client that has left needs no reply.
    let _ = (&*conn).write_all(&data);
}

pub(crate) fn frame(tag: u8, payload: &[u8]) -> Vec<u8> {
    let len = u32::try_from(payload.len()).expect("payloads are far below 4 GiB");

    [&[tag][..], &len.to_be_bytes(), payload].concat()
}
