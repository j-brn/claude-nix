//! The command a child session's tmux session runs: the `claude` launcher in the repository, with
//! the environment and goal the launch record fixes.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use host_service::task;
use nix::sys::stat::{Mode, umask};
use nix::unistd::fchdir;

use crate::record::{Record, goal, remove_task_environment};

pub(crate) fn run(path: &Path) -> Result<(), String> {
    let record = Record::read(path)?;
    let repo = record.open_repository()?;
    let session = record.session();
    let variable = |name: &str| {
        record
            .environment
            .get(name)
            .ok_or_else(|| format!("the record sets no {name}"))
    };
    let out = variable(task::ENV_OUT)?;
    let inbox = format!("{}/repos/{session}/in", variable(task::ENV_DIR)?);
    let goal = goal(&record.brief, out, &inbox);
    let title = match &record.name {
        Some(name) => format!("{name}-{session} ({})", record.task),
        None => format!("{}-{session}", record.task),
    };

    fchdir(&repo).map_err(|e| format!("{}: {e}", record.repository))?;
    // The launcher's umask 077 reaches here through tmux.
    umask(Mode::from_bits_truncate(0o022));

    let mut claude = Command::new(&record.claude);
    let error = remove_task_environment(&mut claude)
        .envs(&record.environment)
        .env("PWD", &record.repository)
        .args(["--permission-mode", "auto", "--name"])
        .arg(title)
        .arg(goal)
        .exec();

    Err(format!("{}: {error}", record.claude))
}
