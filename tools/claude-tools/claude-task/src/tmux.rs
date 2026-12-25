//! Calls to a tmux server: their limits, their output and the socket of a task's server.

use std::fs;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::{self, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use host_service::task;
use nix::sys::termios::{SetArg, SpecialCharacterIndices, cfmakeraw, tcgetattr, tcsetattr};

use crate::files::run_dir;

pub(crate) const TMUX_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const MAX_TMUX_OUTPUT: usize = 64 * 1024;
const QUIET_TENTHS: u8 = 2;

pub(crate) fn tmux_output(command: &mut Command, cap: usize) -> Option<String> {
    host_service::wait(
        command.stderr(Stdio::null()),
        Instant::now() + TMUX_TIMEOUT,
        cap,
    )
    .filter(|(status, _)| status.success())
    .map(|(_, out)| String::from_utf8_lossy(&out).into_owned())
}

/// Attaches the terminal to the session `target` of the server at `sock` until it is left or ends,
/// and drops the input that still arrives for it.
pub(crate) fn attach(tmux: &Path, sock: &Path, target: &str) -> Result<ExitStatus, String> {
    // tmux refuses to nest while `TMUX` is set.
    let status = Command::new(tmux)
        .args(["-uN", "-S"])
        .arg(sock)
        .args(["attach", "-t", target])
        .env_remove("TMUX")
        .status()
        .map_err(|e| format!("{}: {e}", tmux.display()))?;

    // At once, since a ^C in a paste would end this program while the terminal is in normal mode.
    drain_input().map_err(|e| format!("terminal: {e}"))?;

    Ok(status)
}

/// Like [`attach`], but exits with tmux's status when tmux failed.
pub(crate) fn attach_only(tmux: &Path, sock: &Path, target: &str) -> Result<(), String> {
    let status = attach(tmux, sock, target)?;

    if status.success() {
        Ok(())
    } else {
        process::exit(status.code().unwrap_or(1))
    }
}

/// Drops what a terminal on stdin sends until nothing has arrived for a moment, so that the rest of
/// a paste into a session that has ended is no choice here and no command for the shell.
pub(crate) fn drain_input() -> io::Result<()> {
    let mut stdin = io::stdin().lock();

    if !stdin.is_terminal() {
        return Ok(());
    }

    let saved = tcgetattr(&stdin)?;
    let mut raw = saved.clone();

    cfmakeraw(&mut raw);
    // A read then returns nothing, like the end of a file, once the terminal was silent this long.
    raw.control_chars[SpecialCharacterIndices::VMIN as usize] = 0;
    raw.control_chars[SpecialCharacterIndices::VTIME as usize] = QUIET_TENTHS;
    tcsetattr(&stdin, SetArg::TCSANOW, &raw)?;

    let drained = io::copy(&mut stdin, &mut io::sink());

    tcsetattr(&stdin, SetArg::TCSAFLUSH, &saved)?;
    drained.map(drop)
}

/// The socket of the tmux server of task `id`, under the user's runtime directory.
pub(crate) fn task_socket(runtime: &Path, id: &str) -> PathBuf {
    run_socket(&run_dir(runtime, id))
}

/// The socket of the tmux server in a task's run directory.
pub(crate) fn run_socket(run: &Path) -> PathBuf {
    run.join("tmux.sock")
}

/// Whether the session `name` on the task server at `sock` is a child session.
pub(crate) fn is_child(sock: &Path, name: &str) -> bool {
    // A prompt session on that server has a name tmux numbered and no launch record.
    task::is_session(name.as_bytes())
        && fs::symlink_metadata(sock.with_file_name(format!("{name}.json")))
            .is_ok_and(|record| record.is_file())
}
