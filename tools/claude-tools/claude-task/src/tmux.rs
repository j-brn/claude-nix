//! Calls to a tmux server: their limits, their output and the socket of a task's server.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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

/// The socket of the tmux server of task `id`, under the user's runtime directory.
pub(crate) fn task_socket(runtime: &Path, id: &str) -> PathBuf {
    run_socket(&run_dir(runtime, id))
}

/// The socket of the tmux server in a task's run directory.
pub(crate) fn run_socket(run: &Path) -> PathBuf {
    run.join("tmux.sock")
}
