//! Starts, lists, shows and stops the long-running jobs of the repository from inside the jail,
//! through the host broker; exits with 125 when the broker refuses.

use std::ffi::OsString;
use std::{env, process};

use clap::{Parser, value_parser};
use host_service::json_string;
use nix::sys::signal::{SigHandler, Signal, signal};

#[path = "../client.rs"]
mod client;

use client::{ask, fail};

const NAME: &str = "jail-job";

/// Runs commands that must outlive this session, each in a jail of its own.
#[derive(Parser)]
#[command(disable_help_subcommand = true)]
enum Cli {
    /// Starts a shell command as a job, after the user has approved it on the host.
    Start {
        /// The name of the job: 1 to 32 of a-z, 0-9 and -, not starting with -.
        #[arg(long)]
        name: String,
        /// What the job does and what for, in 10 to 120 characters; the prompt shows it.
        #[arg(long, allow_hyphen_values = true)]
        reason: OsString,
        /// Shell string to run in the current directory.
        #[arg(allow_hyphen_values = true)]
        cmd: OsString,
    },
    /// Lists the jobs of this repository, the newest first.
    List,
    /// Prints the end of the output of the newest job of a name.
    Logs {
        name: String,
        /// How many lines, at most 200 and 16 KiB.
        #[arg(short = 'n', value_name = "N", default_value_t = 40, value_parser = value_parser!(u16).range(1..=200))]
        lines: u16,
    },
    /// Tells the newest job of a name to stop; it gets 120 seconds after SIGTERM.
    Stop { name: String },
}

fn run(cli: &Cli) -> i32 {
    let sock = env::var_os("CLAUDE_HOST_EXEC_SOCK").unwrap_or_default();

    if sock.is_empty() {
        return fail(
            NAME,
            "host commands are off for this session (CLAUDE_HOST_EXEC=off), and jobs need them",
        );
    }

    let request = match cli {
        Cli::Start { name, reason, cmd } => {
            let cwd = match env::current_dir() {
                Ok(cwd) => cwd,
                Err(e) => return fail(NAME, &format!("current directory: {e}")),
            };

            format!(
                r#"{{"job": "start", "name": {}, "cmd": {}, "cwd": {}, "reason": {}}}"#,
                json_string(name),
                json_string(&cmd.to_string_lossy()),
                json_string(&cwd.to_string_lossy()),
                json_string(&reason.to_string_lossy())
            )
        }
        Cli::List => r#"{"job": "list"}"#.into(),
        Cli::Logs { name, lines } => format!(
            r#"{{"job": "logs", "name": {}, "lines": {lines}}}"#,
            json_string(name)
        ),
        Cli::Stop { name } => format!(r#"{{"job": "stop", "name": {}}}"#, json_string(name)),
    };

    ask(NAME, &sock, &request)
}

fn main() {
    let cli = Cli::parse();

    // Restores SIGPIPE so `jail-job logs … | head` ends the client.
    // SAFETY: no other thread exists yet, and SIG_DFL is a valid disposition.
    let _ = unsafe { signal(Signal::SIGPIPE, SigHandler::SigDfl) };

    process::exit(run(&cli));
}
