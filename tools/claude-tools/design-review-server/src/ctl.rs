//! The control socket: one command line in, one reply line out, `ok [<output>]` or
//! `error <reason>`.

use std::fs;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, process, thread};

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use host_service::Server;

use crate::page::Page;

const CONNECT_WAIT_MS: u64 = 10_000;
const MAX_COMMAND: u64 = 64;

#[derive(Clone, Copy, Subcommand)]
pub(crate) enum Op {
    /// Publishes the task directory copied into `incoming` and prints its revision number.
    Publish,
    /// Waits for a verdict on the current revision and prints the result line. The newest
    /// wait wins: starting one answers every older wait with verdict `none`.
    Wait,
    /// Prints the state of the current revision, with its verdict whether or not a wait took it.
    Status,
    /// Gives every pending wait the verdict `none` and ends the server.
    Finish,
}

impl Op {
    fn name(self) -> &'static str {
        match self {
            Op::Publish => "publish",
            Op::Wait => "wait",
            Op::Status => "status",
            Op::Finish => "finish",
        }
    }
}

fn connect(socket: &Path) -> Result<UnixStream> {
    let wait = env::var("DR_CTL_WAIT_MS").map_or(Ok(CONNECT_WAIT_MS), |v| {
        v.parse()
            .context("DR_CTL_WAIT_MS is not a number of milliseconds")
    })?;
    let deadline = Instant::now() + Duration::from_millis(wait);

    loop {
        match UnixStream::connect(socket) {
            Ok(conn) => return Ok(conn),
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(100)),
            Err(e) => bail!("the server is not reachable at {}: {e}", socket.display()),
        }
    }
}

/// Sends `op` to the server at `socket`, waiting up to `DR_CTL_WAIT_MS` for it to come up.
pub(crate) fn run(op: Op, socket: &Path) -> Result<()> {
    let conn = connect(socket)?;
    let mut reply = String::new();
    let sent =
        writeln!(&conn, "{}", op.name()).and_then(|()| BufReader::new(&conn).read_line(&mut reply));
    let gone = match &sent {
        Ok(read) => *read == 0,
        Err(e) => matches!(e.kind(), ErrorKind::BrokenPipe | ErrorKind::ConnectionReset),
    };

    // A finish that races another shutdown sees the server end before it can reply.
    if gone && matches!(op, Op::Finish) {
        return Ok(());
    }

    sent?;

    let reply = reply
        .strip_suffix('\n')
        .context("the server closed the connection without a reply")?;

    match reply.split_once(' ').unwrap_or((reply, "")) {
        ("ok", "") => Ok(()),
        ("ok", output) => Ok(writeln!(io::stdout(), "{output}")?),
        ("error", reason) => bail!("{reason}"),
        _ => bail!("unexpected reply {reply:?}"),
    }
}

impl Page {
    fn publish(&self) -> String {
        let published = self.lock().publish(&self.data);

        match published {
            Ok((revision, dropped)) => {
                if let Some(dir) = dropped {
                    // Out of the state, the directory is never served, so a failed removal
                    // only costs space.
                    let _ = fs::remove_dir_all(dir);
                }

                format!("ok {revision}")
            }
            Err(e) => format!("error {}", format!("{e:#}").replace('\n', " ")),
        }
    }

    fn wait(&self, mut conn: &UnixStream) {
        let mut state = self.lock();

        state.waiting += 1;
        state.newest += 1;

        let me = state.newest;

        // Older waits wake up to answer `none`.
        self.changed.notify_all();
        // A closed stderr must not panic while the state lock is held.
        let _ = writeln!(io::stderr(), "design-review-server: waiting for a verdict");

        let (line, taken) = loop {
            if let Some(found) = state.take(&self.task, me) {
                break found;
            }

            state = self
                .changed
                .wait(state)
                .expect("no thread panics while holding the state");
        };

        drop(state);

        let written = writeln!(conn, "ok {line}").is_ok();
        let mut state = self.lock();

        // A wait whose client is gone has delivered nothing.
        if let (false, Some(revision)) = (written, taken) {
            state.restore(revision);
        }

        state.waiting -= 1;
        self.changed.notify_all();
    }
}

impl Server for Page {
    fn handle(&'static self, mut conn: UnixStream) {
        let mut command = String::new();

        if BufReader::new((&conn).take(MAX_COMMAND))
            .read_line(&mut command)
            .is_err()
        {
            return;
        }

        let reply = match command.trim_end() {
            "publish" => self.publish(),
            "wait" => return self.wait(&conn),
            "status" => format!("ok {}", self.lock().status(&self.task)),
            "finish" => {
                self.close();
                // The process ends next either way; a client that is gone needs no reply.
                let _ = conn.write_all(b"ok\n");
                process::exit(0)
            }
            _ => "error unknown command".into(),
        };

        // A client that hung up has no use for the reply.
        let _ = writeln!(conn, "{reply}");
    }

    fn overloaded(&self, mut conn: UnixStream) {
        // The connection is dropped either way, and its client may be gone.
        let _ = conn.write_all(b"error too many connections\n");
    }

    fn spawn_failed(&self, e: &io::Error) {
        eprintln!("design-review-server: no thread for a control connection: {e}");
    }
}
