//! The launcher of a meta orchestrator's task, which starts child sessions in its repositories
//! after a host prompt, and the commands that start a task, run a child and attach to one.

use std::path::PathBuf;
use std::process;

use clap::{Parser, Subcommand};

mod attach;
mod child;
mod clear;
mod config;
mod draw;
mod files;
mod follow;
mod jobs;
mod launch;
mod launcher;
mod list;
mod local_time;
mod meta;
mod nudge;
mod panel;
mod picker;
mod question;
mod record;
mod request;
mod resolve;
mod screen;
mod serve;
mod sessions;
mod start;
mod status;
mod task_id;
mod tmux;
mod trust;
mod view;

use attach::{Attach, attach};
use serve::Serve;
use start::Start;
use view::{Panel, View, show_panel, view};

#[derive(Parser)]
#[command(disable_help_subcommand = true)]
struct Cli {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Serves child session launch requests of one task on `<task-root>/<task>.sock`.
    Serve(Serve),
    /// Creates a task's directories after a confirmation, starts its launcher
    /// and runs the meta orchestrator in the task directory.
    Start(Start),
    /// Runs the child session a launch record describes; the launcher's tmux sessions call it.
    Child { record: PathBuf },
    /// Lists the running sessions and the jobs, attaches to a session or follows a job's log.
    Attach(Attach),
    /// Attaches to a session on the task's tmux server; the meta session's F12 window runs it.
    View(View),
    /// Shows the launcher's panel text in the meta session's side pane; the start and F10 run it.
    Panel(Panel),
}

fn main() {
    // SAFETY: no thread was started yet.
    unsafe { host_service::set_aside_ld() };

    host_prompt::prompt_subcommand();

    let result = match Cli::parse().command {
        Action::Serve(args) => serve::run(args),
        Action::Start(args) => start::run(args),
        Action::Child { record } => child::run(&record),
        Action::Attach(args) => attach(args),
        Action::View(args) => view(args),
        Action::Panel(args) => show_panel(args),
    };

    if let Err(e) = result {
        eprintln!("claude-task: {e}");
        process::exit(1);
    }
}
