//! The host broker's client inside the jail: runs one shell string on the host and
//! exits with its code, 128+N for signal N, or 125 when it did not run.

use std::ffi::OsString;
use std::{env, io, process};

use clap::Parser;
use host_service::json_string;
use nix::sys::signal::{SigHandler, Signal, signal};

#[path = "../client.rs"]
mod client;

use client::{ask, fail};

const NAME: &str = "host-run";

#[derive(Parser)]
struct Cli {
    /// What the command does and what for, in 10 to 120 characters; the prompt shows it.
    #[arg(long, allow_hyphen_values = true)]
    reason: Option<OsString>,
    /// Approves commands and jobs ahead, or ends that, with one line of JSON:
    /// '{"grant":"request","mode":"attended|away","minutes":M,"reason":"…",
    /// "commands":[{"cmd":"…","cwd":"/…","runs":N}],
    /// "jobs":[{"name":"…","cmd":"…","cwd":"/…","runs":N}]}' or '{"grant":"revoke"}'.
    #[arg(long, value_name = "JSON", conflicts_with_all = ["reason", "cmd"])]
    grant: Option<OsString>,
    /// Shell string to run on the host.
    #[arg(allow_hyphen_values = true, required_unless_present = "grant")]
    cmd: Option<OsString>,
}

fn request(cmd: &str, reason: &str) -> io::Result<String> {
    Ok(format!(
        "{{\"cmd\": {}, \"cwd\": {}, \"reason\": {}}}",
        json_string(cmd),
        json_string(&env::current_dir()?.to_string_lossy()),
        json_string(reason)
    ))
}

fn run(cli: &Cli) -> i32 {
    let sock = env::var_os("CLAUDE_HOST_EXEC_SOCK").unwrap_or_default();

    if sock.is_empty() {
        return fail(
            NAME,
            "host commands are disabled (CLAUDE_HOST_EXEC_SOCK is empty)",
        );
    }

    if let Some(grant) = &cli.grant {
        let grant = grant.to_string_lossy();

        return if grant.contains('\n') {
            fail(NAME, "the grant must be a single line")
        } else {
            ask(NAME, &sock, &grant)
        };
    }

    let Some(reason) = &cli.reason else {
        return fail(
            NAME,
            "state a reason: host-run --reason '<what it does and what for>' '<command>'",
        );
    };

    let cmd = cli.cmd.as_deref().unwrap_or_default();

    match request(&cmd.to_string_lossy(), &reason.to_string_lossy()) {
        Ok(request) => ask(NAME, &sock, &request),
        Err(e) => fail(NAME, &format!("current directory: {e}")),
    }
}

fn main() {
    let cli = Cli::parse();

    // Restores SIGPIPE so `host-run … | head` ends the client and with it the host command.
    // SAFETY: no other thread exists yet, and SIG_DFL is a valid disposition.
    let _ = unsafe { signal(Signal::SIGPIPE, SigHandler::SigDfl) };

    process::exit(run(&cli));
}
