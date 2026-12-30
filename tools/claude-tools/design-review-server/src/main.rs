//! The server behind the design review page, and the client of its control socket.

use std::io::{self, Read, Write};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::{env, process};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use review_access::Review;
use tokio::net::TcpListener;

mod area;
mod ctl;
mod files;
mod page;
mod state;
mod web;

use page::Page;
use state::State;

const COOKIE: &str = "dr";
const MAX_CONNECTIONS: usize = 64;

#[derive(Parser)]
#[command(disable_help_subcommand = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Sends one command to the running server over its control socket.
    Ctl {
        #[command(subcommand)]
        op: ctl::Op,
    },
}

fn data_dir() -> PathBuf {
    env::var_os("DR_DATA").map_or_else(|| "/data".into(), PathBuf::from)
}

fn socket_path(data: &Path) -> PathBuf {
    env::var_os("DR_SOCKET").map_or_else(|| data.join("ctl.sock"), PathBuf::from)
}

fn run() -> Result<()> {
    let review = Review::from_env("DR_TOKEN", "DR_ID", COOKIE)?;
    let frame = review.frame_from_env("DR_FRAME")?;
    let task = env::var_os("DR_TASK")
        .unwrap_or_default()
        .into_string()
        .ok()
        .filter(|t| t.len() <= 128 && t.bytes().all(files::name_byte))
        .context("DR_TASK must be at most 128 characters of A-Z, a-z, 0-9, '.', '_' and '-'")?;
    let port: u16 =
        env::var("DR_PORT").map_or(Ok(4966), |v| v.parse().context("DR_PORT is not a port"))?;
    let data = data_dir();
    let socket = socket_path(&data);

    state::prepare(&data).with_context(|| format!("preparing {}", data.display()))?;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()?;
    let listener = runtime
        .block_on(TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)))
        .context("binding the listener")?;
    let (control, mut signals) =
        host_service::listen(&socket).with_context(|| format!("binding {}", socket.display()))?;
    let page: &'static Page = Box::leak(Box::new(Page {
        review,
        frame,
        task,
        data,
        socket,
        state: Mutex::new(State::new()),
        changed: Condvar::new(),
    }));

    host_service::accept(page, control, MAX_CONNECTIONS)?;
    host_service::spawn(move || {
        // A broken wake-up stream ends the page all the same.
        let _ = signals.read(&mut [0]);
        page.end();
    })?;
    host_service::spawn(|| page.expire())?;
    eprintln!(
        "design-review-server: listening on {}",
        listener.local_addr()?.port()
    );

    runtime.block_on(page.serve(listener))
}

fn main() {
    let result = match Cli::parse().command {
        Some(Command::Ctl { op }) => ctl::run(op, &socket_path(&data_dir())),
        None => run(),
    };

    if let Err(e) = result {
        // A closed stderr must not stop the exit.
        let _ = writeln!(io::stderr(), "design-review-server: {e:#}");
        process::exit(1);
    }
}
