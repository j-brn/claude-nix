//! Reclaims disk space from idle Claude worktrees under ROOT, using a scan on stdin.
//! Every safety check fails closed: an error counts as "found" or "blocked", never as "safe".

use std::num::{NonZeroU32, NonZeroU64};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, process};

use clap::Parser;
use clap::builder::{PathBufValueParser, TypedValueParser};
use host_service::absolute;
use nix::sys::prctl::set_dumpable;

mod build_output;
mod checks;
mod scan;
mod sweep;
mod tree;
mod worktrees;

use scan::read_scan;
use sweep::Sweep;

/// Command line of the worker; the settings are env vars or flags.
#[derive(Parser)]
#[command(name = "agent-sweep", bin_name = "agent-sweep")]
struct Cli {
    #[arg(long)]
    dry_run: bool,
    #[arg(value_parser = PathBufValueParser::new().try_map(absolute))]
    root: PathBuf,
    #[arg(
        long,
        env = "AGENT_SWEEP_IDLE_HOURS",
        value_name = "AGENT_SWEEP_IDLE_HOURS",
        value_parser = idle_hours
    )]
    idle_hours: Duration,
    #[arg(
        long,
        env = "AGENT_SWEEP_CARGO_DAYS",
        value_name = "AGENT_SWEEP_CARGO_DAYS"
    )]
    cargo_days: NonZeroU32,
    #[arg(
        long,
        env = "AGENT_SWEEP_BRANCHES",
        value_name = "AGENT_SWEEP_BRANCHES",
        value_delimiter = ':',
        required = true,
        value_parser = branch
    )]
    branches: Vec<String>,
}

fn idle_hours(hours: &str) -> Result<Duration, String> {
    let hours = hours.parse::<NonZeroU64>().map_err(|err| err.to_string())?;

    hours
        .get()
        .checked_mul(60 * 60)
        .map(Duration::from_secs)
        .ok_or_else(|| "too many hours".to_owned())
}

fn branch(name: &str) -> Result<String, &'static str> {
    name.starts_with("refs/")
        .then(|| name.to_owned())
        .ok_or("not a full ref name")
}

fn main() {
    let cli = Cli::parse();

    let Some(busy) = read_scan() else {
        eprintln!("agent-sweep: incomplete scan on stdin, doing nothing");
        process::exit(1);
    };

    for name in ["HOME", "XDG_RUNTIME_DIR"] {
        if !env::var_os(name).is_some_and(|dir| Path::new(&dir).is_absolute()) {
            eprintln!("agent-sweep: {name} is not an absolute path, doing nothing");
            process::exit(1);
        }
    }

    // Repo code in the probes runs as the same user and could otherwise reach the worker's
    // writable root through /proc/<pid>/root, cwd or fd.
    if let Err(err) = set_dumpable(false) {
        eprintln!("agent-sweep: cannot make the worker non-dumpable: {err}");
        process::exit(1);
    }

    if cli.root.is_dir() {
        Sweep {
            root: cli.root,
            dry_run: cli.dry_run,
            busy,
            idle: cli.idle_hours,
            cargo_days: cli.cargo_days.get(),
            branches: cli.branches,
        }
        .run();
    }
}
