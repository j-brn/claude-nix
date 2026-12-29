//! Publishes the pages of review containers: `serve` takes the browsers on a public host, and
//! `connect` links the containers of a machine to it.

use std::net::SocketAddr;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use std::{fs, future};

use anyhow::{Context, Result, ensure};
use axum::http::{HeaderValue, Uri};
use clap::{Args, Parser};
use tokio::net::{TcpListener, TcpSocket};
use usage_format::parse_token_hashes;

mod control;
mod dial;
mod frame;
mod http;
mod registry;
mod shell;
mod tunnel;

use control::Reviews;
use dial::Dialer;
use frame::Frame;
use registry::Registry;
use shell::Shell;

/// Those not yet upgraded.
const MAX_TUNNEL_CONNECTIONS: usize = 2048;
const MAX_BROWSER_CONNECTIONS: usize = 1024;
const SOCKET_BUFFER: u32 = 64 << 10;
const BACKLOG: u32 = 1024;
const MAX_CONTROL_CONNECTIONS: usize = 512;
/// Short, so that silent connections do not keep others out.
const CONTROL_HEAD_TIMEOUT: Duration = Duration::from_secs(1);
const CONTROL_LIFETIME: Duration = Duration::from_secs(15);

#[derive(Parser)]
enum Cli {
    /// Relays browsers to the reviews of the machines.
    Serve(Serve),
    /// Offers the reviews of this machine to the relay.
    Connect(Connect),
}

#[derive(Args)]
struct Serve {
    /// The address of the listener for the machines.
    #[arg(long)]
    tunnel_listen: SocketAddr,
    /// The address of the listener for the review pages, which belongs behind a sign-in.
    #[arg(long)]
    shell_listen: SocketAddr,
    /// The address of the listener for the frames of design reviews.
    #[arg(long)]
    frame_listen: SocketAddr,
    /// The host of the review pages.
    #[arg(long)]
    public_host: String,
    /// The host of the frames.
    #[arg(long)]
    frame_host: String,
    /// The SHA-256 of a machine's token, as <MACHINE>=<64 lowercase hex digits>.
    #[arg(long = "token-hash", required = true)]
    token_hashes: Vec<String>,
}

#[derive(Args)]
struct Connect {
    /// The address of the API that registers reviews.
    #[arg(long)]
    listen: SocketAddr,
    /// The relay, as https://<HOST>[:<PORT>].
    #[arg(long)]
    relay: Uri,
    /// The file that holds the token of this machine.
    #[arg(long)]
    token_file: PathBuf,
    /// The ports that a review may have, as <FIRST>-<LAST>.
    #[arg(long, value_parser = ports)]
    ports: RangeInclusive<u16>,
    /// The file that keeps the reviews over a restart.
    #[arg(long)]
    state_file: PathBuf,
}

fn ports(text: &str) -> Result<RangeInclusive<u16>> {
    let (first, last) = text.split_once('-').context("no `-`")?;
    let ports: RangeInclusive<u16> = first.parse()?..=last.parse()?;

    ensure!(!ports.is_empty(), "the first port is after the last");

    Ok(ports)
}

fn bind(address: SocketAddr, name: &str) -> Result<TcpListener> {
    let listen = || {
        let socket = match address {
            SocketAddr::V4(_) => TcpSocket::new_v4(),
            SocketAddr::V6(_) => TcpSocket::new_v6(),
        }?;

        socket.set_reuseaddr(true)?;
        // The kernel would let a stalled response fill megabytes, which count as the unit's memory.
        socket.set_send_buffer_size(SOCKET_BUFFER)?;
        socket.set_recv_buffer_size(SOCKET_BUFFER)?;
        socket.bind(address)?;
        socket.listen(BACKLOG)
    };

    listen().with_context(|| format!("binding the {name} listener"))
}

fn port(listener: &TcpListener) -> Result<u16> {
    Ok(listener.local_addr()?.port())
}

async fn serve(args: Serve) -> Result<()> {
    let machines = parse_token_hashes(&args.token_hashes)?;
    let registry: &'static Registry = Box::leak(Box::new(Registry::new(machines)));
    let shell = Shell {
        registry,
        host: HeaderValue::try_from(&args.public_host)?,
    };
    let policy = format!(
        "sandbox allow-scripts; frame-ancestors https://{}",
        args.public_host
    );
    let frame = Frame {
        registry,
        host: HeaderValue::try_from(&args.frame_host)?,
        policy: HeaderValue::try_from(policy)?,
    };
    let tunnels = bind(args.tunnel_listen, "tunnel")?;
    let frames = bind(args.frame_listen, "frame")?;
    let shells = bind(args.shell_listen, "shell")?;

    eprintln!("claude-review-relay: tunnel on {}", port(&tunnels)?);
    eprintln!("claude-review-relay: frame on {}", port(&frames)?);
    eprintln!("claude-review-relay: listening on {}", port(&shells)?);
    tokio::spawn(http::serve(
        tunnels,
        tunnel::router(registry),
        MAX_TUNNEL_CONNECTIONS,
        http::HEAD_TIMEOUT,
        // Otherwise the answer to an upgrade would say `Connection: upgrade, close`.
        true,
        None,
    ));
    tokio::spawn(http::serve(
        frames,
        frame::router(Box::leak(Box::new(frame))),
        MAX_BROWSER_CONNECTIONS,
        http::HEAD_TIMEOUT,
        false,
        None,
    ));
    tokio::spawn(http::serve(
        shells,
        shell::router(Box::leak(Box::new(shell))),
        MAX_BROWSER_CONNECTIONS,
        http::HEAD_TIMEOUT,
        false,
        None,
    ));

    future::pending().await
}

async fn connect(args: Connect) -> Result<()> {
    let token = fs::read_to_string(&args.token_file)
        .with_context(|| format!("reading {}", args.token_file.display()))?;
    let token = token.trim();

    ensure!(!token.is_empty(), "the token file is empty");

    let dialer = Dialer::new(&args.relay, token)?;
    let reviews = Reviews::new(dialer, args.ports, args.state_file);
    let reviews: &'static Reviews = Box::leak(Box::new(reviews));
    let listener = TcpListener::bind(args.listen)
        .await
        .context("binding the control listener")?;
    let port = port(&listener)?;

    reviews.load();
    eprintln!("claude-review-relay: listening on {port}");
    tokio::spawn(reviews.maintain());
    http::serve(
        listener,
        control::router(reviews, port),
        MAX_CONTROL_CONNECTIONS,
        CONTROL_HEAD_TIMEOUT,
        false,
        Some(CONTROL_LIFETIME),
    )
    .await;

    Ok(())
}

fn run(cli: Cli) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_io()
        .enable_time()
        .build()?;

    runtime.block_on(async {
        match cli {
            Cli::Serve(args) => serve(args).await,
            Cli::Connect(args) => connect(args).await,
        }
    })
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("claude-review-relay: {e:#}");
            ExitCode::FAILURE
        }
    }
}
