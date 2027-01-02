//! The filter between a session in a jail and GitHub: an MCP server of its own that passes read
//! tools on to GitHub's MCP server by exact name, and waits for workflow runs over a proxy. Neither
//! the session nor what GitHub returns is trusted.

use std::io::{self, Read};
use std::num::NonZeroU64;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process;
use std::time::Duration;

use clap::{Parser, Subcommand};
use host_service::Server;
use tokio::runtime::{Builder, Runtime};

mod github;
mod policy;
mod protocol;
mod repository;
mod server;
mod session;
mod wait;

use github::GitHub;
use session::Filter;

const MAX_CONNECTIONS: usize = 8;

struct Service {
    runtime: Runtime,
    filter: Filter,
}

impl Server for Service {
    fn handle(&'static self, conn: UnixStream) {
        if let Err(e) = self.runtime.block_on(self.filter.serve(conn)) {
            self.filter.note("error", &format!("connection: {e}"));
        }
    }

    fn overloaded(&self, _conn: UnixStream) {
        self.filter.note("refused", "reason=connections");
    }

    fn spawn_failed(&self, e: &io::Error) {
        self.filter.note("error", &format!("thread: {e}"));
    }
}

fn serve(filter: Filter, listen: &Path) -> io::Result<()> {
    let runtime = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let (listener, mut wake) = host_service::listen(listen)?;
    let service: &'static Service = Box::leak(Box::new(Service { runtime, filter }));

    host_service::accept(service, listener, MAX_CONNECTIONS)?;
    wake.read_exact(&mut [0; 1])?;

    host_service::remove_socket(listen)
}

#[derive(Parser)]
#[command(disable_help_subcommand = true)]
struct Cli {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Serves the GitHub tools of one session on a unix socket.
    Serve {
        /// The socket where each connection is a GitHub MCP server of its own.
        #[arg(long)]
        server: PathBuf,
        /// The socket of the proxy that adds the token for GitHub's REST API.
        #[arg(long)]
        proxy: PathBuf,
        /// The length of a second in the limits, which the tests shorten.
        #[arg(long, hide = true, value_name = "MILLISECONDS", default_value = "1000")]
        second: NonZeroU64,
        listen: PathBuf,
        unit: String,
    },
}

fn main() {
    // SAFETY: no thread was started yet.
    unsafe { host_service::drop_ld() };

    match Cli::parse().command {
        Action::Serve {
            server,
            proxy,
            second,
            listen,
            unit,
        } => {
            let filter = Filter {
                unit,
                server: server::Server::new(server),
                github: GitHub::new(proxy),
                second: Duration::from_millis(second.get()),
            };

            if let Err(e) = serve(filter, &listen) {
                eprintln!("github-mcp-filter: {e}");
                process::exit(1);
            }
        }
    }
}
