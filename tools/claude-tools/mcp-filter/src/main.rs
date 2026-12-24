//! The filtering proxy in front of a JetBrains IDE MCP server: passes only read-only navigation
//! tools, with paths confined to the projectPath project below an allowed root; refuses the rest.

use std::net::Ipv4Addr;
use std::process;
use std::time::Duration;

use axum::Router;
use axum::extract::Request;
use clap::Parser;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::time;

mod filter;
mod http;
mod policy;

use filter::{CLIENT_TIMEOUT, Filter};
use http::{MAX_HEAD, MAX_HEADERS};
use policy::allowed_root;

fn run(port: u16, upstream: u16, roots: &[String]) -> Result<(), String> {
    let roots = roots
        .iter()
        .map(|root| allowed_root(root))
        .collect::<Result<_, _>>()?;

    tokio::runtime::Builder::new_multi_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(serve(port, upstream, roots))
}

async fn serve(port: u16, upstream: u16, roots: Vec<String>) -> Result<(), String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let filter: &'static Filter = Box::leak(Box::new(Filter {
        port,
        upstream,
        roots,
    }));
    let router = Router::new().fallback(move |request: Request| filter.handle(request));
    let mut server = http1::Builder::new();

    server
        .timer(TokioTimer::new())
        .max_buf_size(MAX_HEAD)
        .max_header_size(MAX_HEAD)
        .max_headers(MAX_HEADERS)
        .header_read_timeout(CLIENT_TIMEOUT);

    loop {
        let Ok((conn, _)) = listener.accept().await else {
            // Out of descriptors or memory: wait for some to free up.
            time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let service = TowerToHyperService::new(router.clone());

        tokio::spawn(server.serve_connection(TokioIo::new(conn), service));
    }
}

#[derive(Parser)]
struct Cli {
    listen_port: u16,
    upstream_port: u16,
    #[arg(required = true)]
    allowed_root: Vec<String>,
}

fn main() {
    let args = Cli::parse();

    if let Err(e) = run(args.listen_port, args.upstream_port, &args.allowed_root) {
        eprintln!("mcp-filter: {e}");
        process::exit(1);
    }
}
