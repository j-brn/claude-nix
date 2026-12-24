//! Token-checking reverse proxy in front of difit for a human review.

use std::fs::File;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;
use std::{env, thread};

use anyhow::{Context, Result};
use clap::Parser;
use review_access::Review;

mod difit;
mod http;
mod outcome;
mod proxy;

use proxy::Proxy;

const COOKIE: &str = "hr";
const TOKEN: &str = "HR_TOKEN";
const LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Parser)]
struct Cli {
    node: PathBuf,
    difit: PathBuf,
}

fn port_setting(name: &str, default: u16) -> Result<u16> {
    env::var(name).map_or(Ok(default), |v| {
        v.parse().with_context(|| format!("{name} is not a port"))
    })
}

fn run(cli: &Cli) -> Result<()> {
    let review = Review::from_env(TOKEN, "HR_ID", COOKIE)?;
    let port = port_setting("HR_PORT", 4966)?;
    let upstream = port_setting("HR_UPSTREAM_PORT", 4967)?;
    let diff: PathBuf = env::var_os("HR_DIFF").map_or_else(|| "/review.diff".into(), PathBuf::from);
    let signals = host_service::shutdown_signals().context("installing the signal handlers")?;
    let diff = File::open(&diff).with_context(|| format!("opening {}", diff.display()))?;

    let mut difit = Command::new(&cli.node);

    difit.arg(&cli.difit).env_remove(TOKEN);
    difit::start(difit, upstream, diff)?;

    host_service::spawn(|| {
        thread::sleep(LIFETIME);
        difit::fail("the review is still open after 24 hours");
    })?;

    let proxy: &'static Proxy = Box::leak(Box::new(Proxy { review, upstream }));

    tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()?
        .block_on(proxy.serve(port, signals))
}

fn main() {
    if let Err(e) = run(&Cli::parse()) {
        let _ = writeln!(io::stderr(), "human-review-proxy: {e:#}");
        difit::exit(1);
    }
}
