//! A run of the program that unlocks the password vault. It gets the password on stdin.

use std::io::Write;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};
use std::{env, io, thread};

use host_service::close_inherited;

// Those that F7 passes, see `@claude-unlock-env` in `tools/jail-tmux.conf`.
const PASSED: [&str; 8] = [
    "HOME",
    "USER",
    "LANG",
    "GNUPGHOME",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
];
const LOCKED: i32 = 4;
const POLL: Duration = Duration::from_millis(50);
const TERM_WAIT: Duration = Duration::from_secs(2);

/// How a run of the unlock program ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnlockExit {
    /// Status 0: the vault is open and its keys are loaded.
    Unlocked,
    /// Status 4: the password was wrong, or there was none and the vault is locked.
    Locked,
    /// Any other status, or 128 plus the number of the signal that ended the program.
    Failed(i32),
    /// The program could not be started.
    NotStarted,
}

/// Runs the unlock `program` with empty stdin, which loads the keys of a vault that is already open
/// and asks nothing. A program that still runs at `deadline` is stopped with its process group.
pub fn try_unlock(program: &Path, deadline: Instant) -> UnlockExit {
    let Ok(mut run) = UnlockRun::start(program, b"") else {
        return UnlockExit::NotStarted;
    };

    if let Some(exit) = run.wait_until(deadline) {
        return exit;
    }

    run.signal(libc::SIGTERM);

    if let Some(exit) = run.wait_until(Instant::now() + TERM_WAIT) {
        return exit;
    }

    run.signal(libc::SIGKILL);
    run.0.wait().map_or(UnlockExit::Failed(-1), exit_of)
}

pub(crate) struct UnlockRun(Child);

impl UnlockRun {
    pub(crate) fn start(program: &Path, password: &[u8]) -> io::Result<Self> {
        let mut command = Command::new(program);

        command
            .env_clear()
            .envs(PASSED.iter().filter_map(|name| {
                let value = env::var_os(name).filter(|value| !value.is_empty())?;

                Some((name, value))
            }))
            .env("CLAUDE_UNLOCK_STDIN", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .current_dir("/");
        // Its own session, so that it has no terminal and outlives the one the password came from.
        // SAFETY: the closure runs between fork and exec and only calls signal, setsid and
        // close_range.
        unsafe {
            command.pre_exec(|| {
                // The prompt program ignores it, which the program would inherit.
                libc::signal(libc::SIGHUP, libc::SIG_DFL);

                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }

                close_inherited();
                Ok(())
            });
        }

        let mut child = command.spawn()?;
        let mut stdin = child.stdin.take().expect("stdin is piped");

        // The pipe holds all of it, so this never waits. A program that ended without reading it
        // tells why with its status.
        let _ = stdin.write_all(password);

        Ok(Self(child))
    }

    pub(crate) fn try_exit(&mut self) -> Option<UnlockExit> {
        match self.0.try_wait() {
            Ok(status) => status.map(exit_of),
            Err(_) => Some(UnlockExit::Failed(-1)),
        }
    }

    pub(crate) fn terminate(&self) {
        self.signal(libc::SIGTERM);
    }

    fn wait_until(&mut self, deadline: Instant) -> Option<UnlockExit> {
        loop {
            let exit = self.try_exit();

            if exit.is_some() || Instant::now() >= deadline {
                return exit;
            }

            thread::sleep(POLL);
        }
    }

    // Only before an exit was seen: until then the process id cannot belong to another program.
    fn signal(&self, signal: i32) {
        if let Ok(group) = i32::try_from(self.0.id()) {
            // SAFETY: killpg takes no pointers.
            unsafe { libc::killpg(group, signal) };
        }
    }
}

fn exit_of(status: ExitStatus) -> UnlockExit {
    match status.code() {
        Some(0) => UnlockExit::Unlocked,
        Some(LOCKED) => UnlockExit::Locked,
        Some(code) => UnlockExit::Failed(code),
        None => UnlockExit::Failed(status.signal().map_or(-1, |signal| 128 + signal)),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::fd::AsRawFd;
    use std::path::PathBuf;

    use test_support::{WAIT, bash, install_executable, unique, wait_until};

    use super::*;

    fn program(name: &str, body: &str) -> (PathBuf, PathBuf) {
        let base = env::temp_dir().join(unique(&format!("host-prompt-unlock-{name}")));
        let program = base.join("unlock");

        fs::create_dir(&base).unwrap();
        install_executable(
            &program,
            &format!(
                "#!{}\nout={}\n{body}\n",
                bash().display(),
                base.join("out").display()
            ),
        );

        (program, base.join("out"))
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(WAIT)
    }

    #[test]
    fn tells_the_ends_of_the_program_apart() {
        for (body, exit) in [
            ("exit 0", UnlockExit::Unlocked),
            ("exit 4", UnlockExit::Locked),
            ("exit 1", UnlockExit::Failed(1)),
            ("kill -KILL $$", UnlockExit::Failed(137)),
        ] {
            let (program, _) = program("exits", body);

            assert_eq!(try_unlock(&program, soon()), exit, "{body}");
        }

        assert_eq!(
            try_unlock(Path::new("/nonexistent/unlock"), soon()),
            UnlockExit::NotStarted
        );
    }

    #[test]
    fn the_first_try_gives_the_program_an_empty_stdin() {
        let (program, _) = program("empty", "[[ -z $(cat) ]] || exit 1; exit 4");

        assert_eq!(try_unlock(&program, soon()), UnlockExit::Locked);
    }

    #[test]
    fn the_program_gets_the_password_and_nothing_else() {
        let (program, out) = program(
            "contract",
            r#"IFS= read -r -d '' password
[[ /dev/fd/1 -ef /dev/null && /dev/fd/2 -ef /dev/null ]] && quiet=quiet
{
  printf '<%s> %s\n' "$password" "$#"
  echo "$PWD"
  echo "$quiet"
  ( : < /dev/tty ) 2> /dev/null && echo terminal
  for fd in /proc/$$/fd/*; do echo "fd ${fd##*/}"; done
  while IFS= read -r -d '' entry; do echo "env $entry"; done < /proc/$$/environ
} > "$out"
exit 0"#,
        );
        let file = fs::File::open(&program).unwrap();

        // SAFETY: F_DUPFD takes no pointers. The copy is inherited, unlike what std opens.
        assert_eq!(
            unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, 200) },
            200
        );

        let mut run = UnlockRun::start(&program, "pä ss".as_bytes()).unwrap();

        assert_eq!(run.wait_until(soon()), Some(UnlockExit::Unlocked));

        let out = fs::read_to_string(out).unwrap();
        let env: Vec<&str> = out
            .lines()
            .filter_map(|line| line.strip_prefix("env "))
            .collect();

        assert!(out.starts_with("<pä ss> 0\n/\n"), "{out}");
        assert!(
            out.contains("\nquiet\n") && !out.contains("\nterminal\n"),
            "{out}"
        );
        assert!(!out.contains("\nfd 200\n"), "{out}");
        assert!(env.contains(&"CLAUDE_UNLOCK_STDIN=1"));
        assert!(env.iter().all(|entry| {
            let name = entry.split_once('=').unwrap().0;

            name == "CLAUDE_UNLOCK_STDIN" || PASSED.contains(&name)
        }));
    }

    #[test]
    fn a_program_that_never_ends_is_stopped_with_its_children() {
        let (program, out) = program(
            "hangs",
            "PATH=@path@\nsleep 1000 &\necho $! > \"$out\"\nwait",
        );
        let script = fs::read_to_string(&program)
            .unwrap()
            .replace("@path@", &env::var("PATH").unwrap());

        install_executable(&program, &script);

        let exit = try_unlock(&program, Instant::now() + Duration::from_secs(3));
        let started = fs::read_to_string(&out).unwrap();
        let child = Path::new("/proc").join(started.trim());

        assert_eq!(exit, UnlockExit::Failed(143));
        assert!(wait_until(
            || fs::read_to_string(child.join("stat")).map_or(true, |stat| stat.contains(") Z ")),
            WAIT
        ));
    }
}
