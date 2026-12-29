//! The files whose exclusive locks show that a prompt is on screen or waits for a terminal. A held
//! lock of a meta session's pane can also mean that a child's prompt is on the child's own terminal,
//! which the meta session's view may show.

use std::path::{Path, PathBuf};

use host_service::prompt::DIR;

/// The directory of the prompts' sockets and pane locks, under the user's runtime directory.
pub fn prompt_dir(runtime: &Path) -> PathBuf {
    runtime.join(DIR)
}

/// The lock in `dir`, the [`prompt_dir`], of a prompt on the terminal of `pane`, such as `%3`, of
/// the tmux server with the process id `server`.
pub fn pane_lock(dir: &Path, server: &str, pane: &str) -> PathBuf {
    dir.join(format!("{server}.{}.lock", pane.trim_start_matches('%')))
}

/// The lock in `dir`, the [`prompt_dir`], of a prompt that has no terminal to show on, for a
/// session outside a task's launcher; it is held from then until the answer.
pub fn pane_wait_lock(dir: &Path, server: &str, pane: &str) -> PathBuf {
    pane_lock(dir, server, pane).with_extension("wait.lock")
}

/// The lock in a task's run directory of a child session's prompt that has no terminal on the
/// session's own pane, or waits there because of the meta session's; it is held from then until
/// the answer.
pub fn session_wait_lock(run: &Path, session: &str) -> PathBuf {
    run.join(format!("{session}.prompt.lock"))
}
