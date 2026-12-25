//! The host side of the Claude jail: runs claude in a jail unit from CONFIG, the JSON config
//! the home-manager module generates; `job` starts a command that outlives its session, `net`
//! is the network helper and `check` the jail's first command.

mod check;
mod config;
mod exit;
mod gpu;
mod held;
mod jail;
mod job;
mod launch;
mod mcp_servers;
mod mounts;
mod net;
mod preset;
mod repository;
mod root;
mod services;
mod task_binds;
mod wrap;

use std::env;
use std::ffi::OsString;
use std::path::PathBuf;

use clap::Parser;
use clap::builder::{PathBufValueParser, TypedValueParser};
use host_service::absolute;

#[derive(Parser)]
#[command(
    name = "claude-jail",
    disable_help_flag = true,
    override_usage = "claude-jail CONFIG [CLAUDE-ARG...]\n       claude-jail job CONFIG JOB-DIR\n       claude-jail net [--no-ide] CONFIG RUNTIME-DIR JAIL-PID\n       claude-jail check DEV:INO:PATH... -- COMMAND [ARG...]"
)]
struct Cli {
    #[arg(value_parser = PathBufValueParser::new().try_map(absolute))]
    config: PathBuf,
}

#[derive(Parser)]
#[command(bin_name = "claude-jail job")]
struct JobCli {
    #[arg(value_parser = PathBufValueParser::new().try_map(absolute))]
    config: PathBuf,
    #[arg(value_parser = PathBufValueParser::new().try_map(absolute))]
    job_dir: PathBuf,
}

fn main() {
    let args: Vec<OsString> = env::args_os().collect();

    // The jail's first command keeps the `LD_*` variables of `passEnv`.
    if args.get(1).is_some_and(|mode| mode == "check") {
        check::main(&args[1..]);
    }

    // SAFETY: no thread was started yet.
    unsafe { host_service::set_aside_ld() };

    if args.get(1).is_some_and(|mode| mode == "job") {
        let cli = JobCli::parse_from(&args[1..]);

        job::main(&cli.config, &cli.job_dir);
    }

    if args.get(1).is_some_and(|mode| mode == "net") {
        net::main(&args[1..]);
    }

    // clap sees only CONFIG: claude's own arguments, `--`, `-h` and `net` included, pass through unparsed.
    let (head, claude) = args.split_at(args.len().min(2));
    let cli = Cli::parse_from(head);

    launch::main(&cli.config, claude)
}
