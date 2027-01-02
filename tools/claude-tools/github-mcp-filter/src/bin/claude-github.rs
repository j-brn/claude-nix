//! The client of the GitHub filter inside the jail: the stdio MCP server that Claude Code starts,
//! which passes the lines on to the filter's socket and back.

use std::error::Error;
use std::io::{self, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{env, process};

const SOCKET: &str = "CLAUDE_GITHUB_MCP_SOCK";

static INPUT_ENDED: AtomicBool = AtomicBool::new(false);

// `io::copy` would splice, which keeps a pipe locked, and its other side stuck, until data comes.
fn pass(mut from: impl Read, mut to: impl Write) -> io::Result<()> {
    let mut chunk = [0; 64 * 1024];

    loop {
        match from.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(read) => {
                to.write_all(&chunk[..read])?;
                to.flush()?;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let sock = env::var_os(SOCKET)
        .filter(|sock| !sock.is_empty())
        .ok_or(format!("GitHub is not available here ({SOCKET} is empty)"))?;
    let conn =
        UnixStream::connect(sock).map_err(|e| format!("the filter cannot be reached: {e}"))?;
    let requests = conn.try_clone()?;

    // The process does not wait for this thread, which may hang in a read when the filter ends.
    host_service::spawn(move || {
        let ended = pass(io::stdin().lock(), &requests).is_ok();

        INPUT_ENDED.store(ended, Ordering::SeqCst);
        // The filter closes the connection then, after the replies it has written.
        let _ = requests.shutdown(Shutdown::Write);
    })?;

    match pass(conn, io::stdout().lock()) {
        Err(e) if e.kind() != ErrorKind::ConnectionReset => Err(e.into()),
        _ if INPUT_ENDED.load(Ordering::SeqCst) => Ok(()),
        _ => Err("the filter closed the connection".into()),
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("claude-github: {e}");
        process::exit(1);
    }
}
