//! The service that stores each host's daily token totals and limits, and shows them as
//! metrics.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Parser;
use tokio::net::TcpListener;

mod days;
mod files;
mod hub;
mod limits;
mod machine_files;
mod metrics;
mod tokens;
mod web;

use hub::Hub;
use tokens::Tokens;

#[derive(Parser)]
struct Cli {
    /// The address of the listener for the hosts.
    #[arg(long)]
    listen: SocketAddr,
    /// The address of the listener for the metrics, which needs no token.
    #[arg(long)]
    metrics_listen: SocketAddr,
    /// The directory that holds the stored files.
    #[arg(long)]
    state_dir: PathBuf,
    /// The SHA-256 of a machine's token, as <MACHINE>=<64 lowercase hex digits>.
    #[arg(long = "token-hash", required = true)]
    token_hashes: Vec<String>,
}

fn run(cli: &Cli) -> Result<()> {
    let tokens = Tokens::new(&cli.token_hashes)?;
    let hub = Hub::open(&cli.state_dir, tokens)
        .with_context(|| format!("loading {}", cli.state_dir.display()))?;
    let hub: &'static Hub = Box::leak(Box::new(hub));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .enable_io()
        .enable_time()
        .build()?;

    runtime.block_on(async {
        let metrics = TcpListener::bind(cli.metrics_listen)
            .await
            .context("binding the metrics listener")?;
        let usage = TcpListener::bind(cli.listen)
            .await
            .context("binding the listener")?;

        eprintln!(
            "claude-usage-hub: metrics on {}",
            metrics.local_addr()?.port()
        );
        eprintln!(
            "claude-usage-hub: listening on {}",
            usage.local_addr()?.port()
        );
        tokio::spawn(web::serve(metrics, web::metrics_router(hub)));
        web::serve(usage, web::usage_router(hub)).await;

        Ok(())
    })
}

fn main() -> ExitCode {
    match run(&Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("claude-usage-hub: {e:#}");
            ExitCode::FAILURE
        }
    }
}
