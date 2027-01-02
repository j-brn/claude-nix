//! The launcher's client inside the meta orchestrator's jail: sends one launch, name, nudge,
//! grant or revoke request and prints the reply line. Exits 0 when every repository started, the
//! name was registered, the child was nudged, the launches were approved ahead or that approval
//! was revoked, 1 when anything was refused, and 125 when no reply came.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::{env, io, process};

use clap::Parser;
use host_service::{NOT_RUN, task};
use nix::sys::signal::{SigHandler, Signal, signal};
use serde::Deserialize;

#[derive(Parser)]
struct Cli {
    /// The request, such as `{"launch":[{"repo":"/abs/path","brief":"brief-1.md"}]}`,
    /// `{"name":"<name>"}`, `{"nudge":"<session>"}`,
    /// `{"grant":{"mode":"attended","minutes":720,"launches":[{"repo":"/abs/path","count":1}]}}`
    /// or `{"revoke":{}}`.
    #[arg(allow_hyphen_values = true)]
    request: String,
}

#[derive(Deserialize)]
struct Reply {
    started: Vec<serde::de::IgnoredAny>,
    refused: Vec<serde::de::IgnoredAny>,
}

fn fail(reason: &str) -> i32 {
    let _ = io::stderr().write_all(format!("task-launch: {reason}\n").as_bytes());

    NOT_RUN
}

fn run(request: &str) -> i32 {
    let path = env::var_os(task::ENV_SOCK).unwrap_or_default();

    if path.is_empty() {
        return fail("no launcher for this session (CLAUDE_TASK_SOCK is empty)");
    }

    let sent = UnixStream::connect(&path).and_then(|mut conn| {
        conn.write_all(format!("{request}\n").as_bytes())?;
        Ok(conn)
    });
    let conn = match sent {
        Ok(conn) => conn,
        Err(e) => return fail(&format!("launcher unreachable: {e}")),
    };
    let mut line = String::new();

    if BufReader::new(conn).read_line(&mut line).is_err() || !line.ends_with('\n') {
        return fail("launcher closed the connection");
    }

    let mut out = io::stdout().lock();

    if let Err(e) = out.write_all(line.as_bytes()).and_then(|()| out.flush()) {
        fail(&e.to_string());
        return 1;
    }

    match serde_json::from_str::<Reply>(&line) {
        Ok(reply) if !reply.started.is_empty() && reply.refused.is_empty() => 0,
        _ => 1,
    }
}

fn main() {
    let Cli { request } = Cli::parse();

    // Restores SIGPIPE so `task-launch … | head` ends quietly.
    // SAFETY: no other thread exists yet, and SIG_DFL is a valid disposition.
    let _ = unsafe { signal(Signal::SIGPIPE, SigHandler::SigDfl) };

    process::exit(run(&request));
}
