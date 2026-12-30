//! The host broker: runs each shell string a jail requests once the user approves it, or has
//! approved it ahead in a grant, and streams the output back, and starts, lists and stops the jobs
//! of its repository; invalid requests are refused before any prompt.

use std::ffi::OsString;
use std::io::{self, Read};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process;

use clap::{Parser, Subcommand};
use host_prompt::Prompt;
use nix::sys::signal::Signal;

mod broker;
mod cwd;
mod exec;
mod grant;
mod job;
mod request;
mod unlock;
mod writable;

use broker::Broker;
use exec::{RUNNING, signal_group};
use job::Programs;
use unlock::UnlockArgs;

const MAX_CONNECTIONS: usize = 16;

fn serve(broker: &'static Broker, listen: &Path) -> io::Result<()> {
    let (listener, mut wake) = host_service::listen(listen)?;

    host_service::accept(broker, listener, MAX_CONNECTIONS)?;
    wake.read_exact(&mut [0; 1])?;

    for &pgid in RUNNING
        .lock()
        .expect("no thread panics while holding RUNNING")
        .iter()
    {
        signal_group(pgid, Signal::SIGTERM);
    }

    broker.close();

    host_service::remove_socket(listen)
}

#[derive(Parser)]
#[command(disable_help_subcommand = true)]
struct Cli {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Serves host command requests on a unix socket.
    Serve {
        #[arg(long)]
        zenity: PathBuf,
        /// A tmux binary to show prompts in a tmux session of their own on the jail's terminal.
        #[arg(long)]
        tmux: Option<PathBuf>,
        /// Seconds before an unanswered prompt is denied.
        #[arg(long, value_name = "SECONDS")]
        prompt_timeout: NonZeroU32,
        #[arg(long)]
        bash: PathBuf,
        /// The task whose meta orchestrator this broker serves.
        #[arg(long, value_name = "TASK")]
        meta: Option<String>,
        #[command(flatten)]
        programs: Programs,
        #[command(flatten)]
        unlock: UnlockArgs,
        listen: PathBuf,
        unit: OsString,
        git_root: PathBuf,
        writable: Vec<PathBuf>,
    },
}

fn main() {
    // SAFETY: no thread was started yet.
    unsafe { host_service::drop_ld() };

    host_prompt::prompt_subcommand();

    match Cli::parse().command {
        Action::Serve {
            zenity,
            tmux,
            prompt_timeout,
            bash,
            meta,
            programs,
            unlock,
            listen,
            unit,
            git_root,
            writable,
        } => {
            let prompt = Prompt::new(zenity, prompt_timeout.get()).with_tmux(tmux);
            let started = Broker::new(prompt, &bash, &unit, &git_root, &writable, meta, programs)
                .map(|broker| broker.with_unlock(unlock))
                .and_then(|broker| serve(Box::leak(Box::new(broker)), &listen));

            if let Err(e) = started {
                eprintln!("host-exec: {e}");
                process::exit(1);
            }
        }
    }
}
