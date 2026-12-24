//! The user's way to attach to a child session of a task, or to list them.

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use clap::Args;
use host_service::{json_string, task};

use crate::config::Config;
use crate::files::env_dir;
use crate::request::check_task;
use crate::resolve::resolve_task;
use crate::tmux::task_socket;

#[derive(Args)]
pub(crate) struct Attach {
    /// The configuration file `start` reads; only `tmux` is used.
    config: PathBuf,
    /// The task's name or id.
    task: String,
    /// The session slug of the child session to attach to; without it the task's sessions are
    /// listed.
    slug: Option<String>,
}

pub(crate) fn attach(args: Attach) -> Result<(), String> {
    check_task(&args.task)?;

    if let Some(slug) = args
        .slug
        .as_deref()
        .filter(|slug| !task::is_session(slug.as_bytes()))
    {
        return Err(format!("invalid slug {}", json_string(slug)));
    }

    let config = Config::load(&args.config)?;
    let id = resolve_task(&env_dir("HOME")?.join(task::ROOT), &args.task)?;
    let label = if id == args.task {
        id.clone()
    } else {
        format!("{} ({id})", args.task)
    };
    let sock = task_socket(&env_dir("XDG_RUNTIME_DIR")?, &id);

    if sock.symlink_metadata().is_err() {
        return Err(format!("task {label} has no child session running"));
    }

    if id != args.task {
        println!("Task: {label}");
    }

    let mut tmux = Command::new(&config.tmux);

    tmux.arg("-N").arg("-S").arg(sock);

    match args.slug {
        Some(slug) => tmux.args(["attach", "-t", &format!("={slug}")]),
        None => tmux.arg("list-sessions"),
    };

    Err(format!("{}: {}", config.tmux.display(), tmux.exec()))
}
