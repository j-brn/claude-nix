//! The host broker's client inside the jail: runs one shell string on the host and
//! exits with its code, 128+N for signal N, or 125 when it did not run.

use std::ffi::{OsStr, OsString};
use std::io::{BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::{env, io, process};

use clap::Parser;
use host_service::{EXIT, NOT_RUN, STDOUT, json_string};
use nix::sys::signal::{SigHandler, Signal, signal};

#[derive(Parser)]
struct Cli {
    /// What the command does and what for, in 10 to 120 characters; the prompt shows it.
    #[arg(long, allow_hyphen_values = true)]
    reason: Option<OsString>,
    /// Shell string to run on the host.
    #[arg(allow_hyphen_values = true)]
    cmd: OsString,
}

fn fail(reason: &str) -> i32 {
    let _ = io::stderr().write_all(format!("host-run: {reason}\n").as_bytes());

    NOT_RUN
}

fn connect(path: &OsStr, cmd: &str, reason: &str) -> io::Result<UnixStream> {
    let mut conn = UnixStream::connect(path)?;
    let cwd = env::current_dir()?;
    let request = format!(
        "{{\"cmd\": {}, \"cwd\": {}, \"reason\": {}}}\n",
        json_string(cmd),
        json_string(&cwd.to_string_lossy()),
        json_string(reason)
    );

    conn.write_all(request.as_bytes())?;

    Ok(conn)
}

fn run(cmd: &str, reason: Option<&OsStr>) -> i32 {
    let path = env::var_os("CLAUDE_HOST_EXEC_SOCK").unwrap_or_default();

    if path.is_empty() {
        return fail("host commands are disabled (CLAUDE_HOST_EXEC_SOCK is empty)");
    }

    let Some(reason) = reason else {
        return fail("state a reason: host-run --reason '<what it does and what for>' '<command>'");
    };
    let conn = match connect(&path, cmd, &reason.to_string_lossy()) {
        Ok(conn) => conn,
        Err(e) => return fail(&format!("broker unreachable: {e}")),
    };
    let mut reader = BufReader::new(conn);
    let mut head = [0; 5];

    while reader.read_exact(&mut head).is_ok() {
        let [tag, len @ ..] = head;
        let mut payload = Vec::new();

        if (&mut reader)
            .take(u64::from(u32::from_be_bytes(len)))
            .read_to_end(&mut payload)
            .is_err()
        {
            break;
        }

        if let (EXIT, Ok(code)) = (tag, <[u8; 4]>::try_from(payload.as_slice())) {
            return i32::from_be_bytes(code);
        }

        let written = if tag == STDOUT {
            let mut out = io::stdout().lock();

            out.write_all(&payload).and_then(|()| out.flush())
        } else {
            io::stderr().write_all(&payload)
        };

        if let Err(e) = written {
            fail(&e.to_string());
            return 1;
        }
    }

    fail("broker closed the connection")
}

fn main() {
    let Cli { reason, cmd } = Cli::parse();

    // Restores SIGPIPE so `host-run … | head` ends the client and with it the host command.
    // SAFETY: no other thread exists yet, and SIG_DFL is a valid disposition.
    let _ = unsafe { signal(Signal::SIGPIPE, SigHandler::SigDfl) };

    process::exit(run(&cmd.to_string_lossy(), reason.as_deref()));
}
