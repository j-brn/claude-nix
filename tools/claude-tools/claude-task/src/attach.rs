//! The user's way to attach to a running session.

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use clap::Args;
use host_service::{json_string, task};

use crate::config::Config;
use crate::files::env_dir;
use crate::picker::pick;
use crate::request::check_task;
use crate::resolve::resolve_task;
use crate::tmux::task_socket;

#[derive(Args)]
pub(crate) struct Attach {
    /// The configuration file `start` reads; only `tmux` is used.
    config: PathBuf,
    /// The start of a repository's name, of a task's name or id or of a session slug, or the
    /// process id a session's socket is named after; without it every session is listed.
    word: Option<String>,
    /// The session slug of the child session to attach to; the word before it is then the task's
    /// name or id.
    slug: Option<String>,
}

pub(crate) fn attach(args: Attach) -> Result<(), String> {
    let (Some(name), Some(slug)) = (&args.word, &args.slug) else {
        return pick(&Config::load(&args.config)?.tmux, args.word.as_deref());
    };

    check_task(name)?;

    if !task::is_session(slug.as_bytes()) {
        return Err(format!("invalid slug {}", json_string(slug)));
    }

    let config = Config::load(&args.config)?;
    let id = resolve_task(&env_dir("HOME")?.join(task::ROOT), name)?;
    let label = if id == *name {
        id.clone()
    } else {
        format!("{name} ({id})")
    };
    let sock = task_socket(&env_dir("XDG_RUNTIME_DIR")?, &id);

    if sock.symlink_metadata().is_err() {
        return Err(format!("task {label} has no child session running"));
    }

    if id != *name {
        println!("Task: {label}");
    }

    // tmux refuses to nest while `TMUX` is set.
    let error = Command::new(&config.tmux)
        .arg("-N")
        .arg("-S")
        .arg(sock)
        .args(["attach", "-t", &format!("={slug}")])
        .env_remove("TMUX")
        .exec();

    Err(format!("{}: {error}", config.tmux.display()))
}
