//! Copies a code block or a link of a session's last answers to the clipboard. It runs in a tmux
//! popup on the host and reads what the session's jail wrote, so it trusts none of it.

use std::path::PathBuf;
use std::{env, panic, process};

use anyhow::{Context, Result, ensure};
use clap::Parser;
use clap::builder::{PathBufValueParser, TypedValueParser};
use clap::value_parser;

mod clean;
mod tmux;
mod transcript;
mod ui;

#[derive(Parser)]
struct Cli {
    /// The tmux program.
    #[arg(long, value_parser = PathBufValueParser::new().try_map(host_service::absolute))]
    tmux: PathBuf,
    /// The process id of the tmux client that opened the popup.
    #[arg(value_parser = value_parser!(u32).range(1..))]
    client: u32,
    /// The process id of the session's claude-jail, which runs in Claude's pane.
    #[arg(value_parser = value_parser!(u32).range(1..))]
    pane: u32,
}

fn main() {
    // SAFETY: no thread was started yet.
    unsafe { host_service::drop_ld() };

    // The default message can quote the transcript with its escape sequences.
    panic::set_hook(Box::new(|info| {
        let place = info.location().map(ToString::to_string);

        eprintln!("claude-copy: bug at {}", place.unwrap_or_default());
    }));

    if let Err(e) = run() {
        ui::report(&format!("{e:#}"));
        process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::try_parse()
        .ok()
        .context("usage: claude-copy --tmux <path> <client pid> <pane pid>")?;
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .context("HOME is not an absolute path")?;
    let entries = transcript::entries(&home, cli.pane)?;

    ensure!(
        !entries.is_empty(),
        "the last answers hold no code block and no link"
    );

    let session = tmux::session_name(&cli.tmux, cli.pane)?;

    if let Some(entry) = ui::choose(&session, &entries).context("terminal")? {
        tmux::copy(&cli.tmux, cli.client, &entry.text).context("nothing was copied")?;
    }

    Ok(())
}
