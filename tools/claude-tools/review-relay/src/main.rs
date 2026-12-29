//! Publishes the pages of review containers: `serve` takes the browsers on a public host.

use std::future;
use std::net::SocketAddr;
use std::process::ExitCode;

use anyhow::{Context, Result, ensure};
use axum::http::HeaderValue;
use clap::{Args, Parser};
use tokio::net::{TcpListener, TcpSocket};
use usage_format::parse_token_hashes;

mod frame;
mod http;
mod registry;
mod shell;
mod tunnel;

use frame::Frame;
use registry::Registry;
use shell::Shell;

/// Those not yet upgraded.
const MAX_TUNNEL_CONNECTIONS: usize = 2048;
const MAX_BROWSER_CONNECTIONS: usize = 1024;
const SOCKET_BUFFER: u32 = 64 << 10;
const BACKLOG: u32 = 1024;

#[derive(Parser)]
enum Cli {
    /// Relays browsers to the reviews of the machines.
    Serve(Serve),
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
    #[arg(long, value_parser = host)]
    public_host: String,
    /// The host of the frames.
    #[arg(long, value_parser = host)]
    frame_host: String,
    /// The SHA-256 of a machine's token, as <MACHINE>=<64 lowercase hex digits>.
    #[arg(long = "token-hash", required = true)]
    token_hashes: Vec<String>,
}

fn host(text: &str) -> Result<String> {
    // Any other character could add to the headers it ends up in.
    ensure!(
        !text.is_empty()
            && text
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-')),
        "not a host of lowercase letters, digits, '.' and '-'"
    );

    Ok(text.to_owned())
}

async fn bind(address: SocketAddr, name: &str) -> Result<TcpListener> {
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
    let tunnels = bind(args.tunnel_listen, "tunnel").await?;
    let frames = bind(args.frame_listen, "frame").await?;
    let shells = bind(args.shell_listen, "shell").await?;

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

fn run(cli: Cli) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_io()
        .enable_time()
        .build()?;

    runtime.block_on(async {
        match cli {
            Cli::Serve(args) => serve(args).await,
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
