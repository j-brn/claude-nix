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
use std::time::Duration;
use std::{env, fs, io};

use host_prompt::{Answer, Prompt};
use host_service::{
    EXIT, NOT_RUN, STDERR, Server, close_inherited, gone, json_string, printable, wrap_words,
};
use nix::fcntl::OFlag;
use nix::unistd::{User, fchdir, getuid, setsid};

use crate::request::{Refusal, Request, WRAP, parse, valid_reason, wrap};
use crate::writable::{Writable, realpath};

const MAX_REQUEST: usize = 4096;
const MAX_CMD: usize = 1000;
const MAX_CWD: usize = 300;

pub(crate) struct Broker {
    unit: String,
    git_root: String,
    root: PathBuf,
    writable: Writable,
    user: String,
    bash: PathBuf,
    prompt: Prompt,
    meta: Option<String>,
}

impl Broker {
    pub(crate) fn new(
        prompt: Prompt,
        bash: &Path,
        unit: &OsStr,
        git_root: &Path,
        writable: &[PathBuf],
        meta: Option<String>,
    ) -> io::Result<Self> {
        let cwd = env::current_dir()?;
        let roots: Vec<PathBuf> = [git_root]
            .into_iter()
            .chain(writable.iter().map(PathBuf::as_path))
            .map(|p| cwd.join(p))
            .collect();
        let user = User::from_uid(getuid())
            .ok()
            .flatten()
            .ok_or_else(|| io::Error::other("no passwd entry for this user"))?
            .name;

        Ok(Self {
            unit: unit.to_string_lossy().into_owned(),
            git_root: git_root.to_string_lossy().into_owned(),
            root: realpath(&cwd.join(git_root)),
            writable: Writable::new(&roots),
            user,
            bash: bash.into(),
            prompt,
            meta,
        })
    }

    pub(crate) fn note(&self, kind: &str, detail: &str) {
        // A closed journal pipe must not take the broker down with it.
        let _ = writeln!(io::stdout().lock(), "{} {kind} {detail}", self.unit);
    }

    fn reply(&self, conn: &UnixStream, message: &str) {
        let data = [
            frame(STDERR, format!("host-run: {message}\n").as_bytes()),
            frame(EXIT, &NOT_RUN.to_be_bytes()),
        ]
        .concat();

        let _ = (&*conn).write_all(&data);
    }

    fn refuse(&self, conn: &UnixStream, refusal: Refusal) {
        self.reply(conn, &refusal.describe(&self.git_root).1);
    }

    fn invalid(&self, conn: &UnixStream, refusal: Refusal, cmd: &str) {
        let (key, message) = refusal.describe(&self.git_root);
        let head: String = cmd.chars().take(200).collect();

        self.note(
            "invalid",
            &format!("reason={key} cmd={}", json_string(&head)),
        );
        self.reply(conn, &message);
    }

    fn answer(&'static self, conn: Arc<UnixStream>) {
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

        // Refused before any filesystem access: with a prompt open, replies that
        // differ by cwd would tell the jail which host paths exist, unseen.
        if self.prompt.is_open() {
            self.note("refused", "reason=prompt-open");
            return self.refuse(&conn, Refusal::Refused);
        }

        if !line.ends_with(b"\n") || line.len() > MAX_REQUEST {
            return self.invalid(&conn, Refusal::Length, &String::from_utf8_lossy(&line));
        }

        let request = match parse(&line) {
            Ok(request) => request,
            Err(refusal) => {
                return self.invalid(&conn, refusal, &String::from_utf8_lossy(&line));
            }
        };

        let Request { cmd, cwd, reason } = &request;

        if !printable(cmd.as_bytes()) || !printable(cwd.as_bytes()) {
            return self.invalid(&conn, Refusal::ControlChar, cmd);
        }

        if cmd.is_empty() || cmd.len() > MAX_CMD {
            return self.invalid(&conn, Refusal::Length, cmd);
        }

        if !valid_reason(reason) {
            return self.invalid(&conn, Refusal::Reason, cmd);
        }

        if !cwd.starts_with('/') {
            return self.invalid(&conn, Refusal::CwdOutside, cmd);
        }

        let opened = OpenOptions::new()
            .read(true)
            .custom_flags((OFlag::O_PATH | OFlag::O_DIRECTORY).bits())
            .open(cwd);
        let Ok(dir) = opened else {
            return self.invalid(&conn, Refusal::CwdMissing, cmd);
        };

        if let Some(child) = self.start(&conn, &request, &dir) {
            self.stream(conn, child, request.cmd);
        }
    }

    fn start(&self, conn: &UnixStream, request: &Request, dir: &File) -> Option<Child> {
        let real = self.check_cwd(conn, &request.cmd, dir)?;

        if !self.confirm(conn, request, &real) {
            return None;
        }

        self.run_bash(conn, &request.cmd, dir)
    }

    fn check_cwd(&self, conn: &UnixStream, cmd: &str, dir: &File) -> Option<String> {
        let fd = dir.as_raw_fd();
        let real = match fs::read_link(format!("/proc/self/fd/{fd}")) {
            Ok(real) => real,
            Err(e) => {
                self.note(
                    "error",
                    &format!("cwd unreadable: {e} cmd={}", json_string(cmd)),
                );
                self.reply(conn, &format!("could not start: {e}"));
                return None;
            }
        };

        if !real.starts_with(&self.root) {
            self.invalid(conn, Refusal::CwdOutside, cmd);
            return None;
        }

        // The jail can name a directory with control characters and reach it through an ASCII symlink.
        let Some(real) = real.to_str().filter(|real| printable(real.as_bytes())) else {
            self.invalid(conn, Refusal::ControlChar, cmd);
            return None;
        };

        if real.len() > MAX_CWD {
            self.invalid(conn, Refusal::CwdLength, cmd);
            return None;
        }

        Some(real.to_owned())
    }

    fn confirm(&self, conn: &UnixStream, request: &Request, real: &str) -> bool {
        // The jail's values are printable ASCII, so only the broker writes a line break or MARK,
        // and --no-wrap keeps zenity from adding a row of their text without it.
        let (who, writers) = match &self.meta {
            Some(id) => (
                format!("{}, the meta orchestrator of task {id},", self.unit),
                "this task's jails",
            ),
            None => (self.unit.clone(), "the jail"),
        };
        let sentence = format!(
            "Claude jail {who} asks to run on the host as {} (sudo = root, no password); \
             {writers} can write to:",
            self.user
        );
        let roots = self.writable.describe();
        let list = roots.join(", ");
        // The jail can create a root whose name would begin a row anywhere in it.
        let intro = if roots
            .iter()
            .any(|root| root.contains(' ') || root.len() > WRAP)
        {
            format!("{}\n{}", wrap_words(&sentence, WRAP), wrap(&list))
        } else {
            wrap_words(&format!("{sentence} {list}."), WRAP)
        };
        let text = format!(
            "{intro}\n\ncwd:\n{}\n\n{}\n\nUnchecked reason from the session:\n{}",
            wrap(real),
            wrap(&request.cmd),
            wrap(&request.reason)
        );
        let decision = match self.prompt.ask(
            &["--title=Claude host command", "--width=760", "--no-wrap"],
            &text,
            &|| !gone(conn),
        ) {
            Answer::Allowed | Answer::Refused if gone(conn) => Err(Refusal::Gone),
            Answer::Allowed => Ok(()),
            Answer::Denied | Answer::Extra => Err(Refusal::Denied),
            Answer::Refused => Err(Refusal::Refused),
            Answer::NoTerminal => Err(Refusal::NoTerminal),
        };
        let kind =
            decision.map_or_else(|refusal| refusal.describe(&self.git_root).0, |()| "allowed");
        let meta = self
            .meta
            .as_ref()
            .map_or_else(String::new, |id| format!("meta={id} "));

        self.note(
            kind,
            &format!(
                "{meta}cwd={} cmd={} reason={}",
                json_string(real),
                json_string(&request.cmd),
                json_string(&request.reason)
            ),
        );

        if let Err(refusal) = decision {
            self.refuse(conn, refusal);
            return false;
        }

        true
    }

    fn run_bash(&self, conn: &UnixStream, cmd: &str, dir: &File) -> Option<Child> {
        let fd = dir.as_raw_fd();
        let mut command = Command::new(&self.bash);

        command
            .arg("-c")
            .arg(cmd)
            .env_clear()
            .envs(self.writable.safe_env())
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
                self.reply(conn, &format!("could not start: {e}"));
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
        self.refuse(&conn, Refusal::Connections);
    }

    fn spawn_failed(&self, e: &io::Error) {
        self.note("error", &format!("thread: {e}"));
    }
}

pub(crate) fn frame(tag: u8, payload: &[u8]) -> Vec<u8> {
    let len = u32::try_from(payload.len()).expect("payloads are at most 64 KiB");

    [&[tag][..], &len.to_be_bytes(), payload].concat()
}
