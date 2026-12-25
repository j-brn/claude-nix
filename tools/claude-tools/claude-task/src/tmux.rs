//! Calls to a tmux server: their limits, their output and the socket of a task's server.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use host_service::task;

use crate::files::run_dir;

pub(crate) const TMUX_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const MAX_TMUX_OUTPUT: usize = 64 * 1024;

pub(crate) fn tmux_output(command: &mut Command, cap: usize) -> Option<String> {
    host_service::wait(
        command.stderr(Stdio::null()),
        Instant::now() + TMUX_TIMEOUT,
        cap,
    )
    .filter(|(status, _)| status.success())
    .map(|(_, out)| String::from_utf8_lossy(&out).into_owned())
}

/// The command that attaches the terminal to the session `target` of the server at `sock`.
pub(crate) fn attach_command(tmux: &Path, sock: &Path, target: &str) -> Command {
    let mut command = Command::new(tmux);

    // tmux refuses to nest while `TMUX` is set.
    command
        .args(["-uN", "-S"])
        .arg(sock)
        .args(["attach", "-t", target])
        .env_remove("TMUX");

    command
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
