//! The client of the GitHub filter inside the jail: the stdio MCP server that Claude Code starts,
//! which passes the lines on to the filter's socket and back, and the commands that have writes
//! approved ahead or end that.

use std::error::Error;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{env, process};

use host_service::NOT_RUN;
use serde_json::{Value, json};

const SOCKET: &str = "CLAUDE_GITHUB_MCP_SOCK";
const USAGE: &str = "usage: claude-github [grant attended|away MINUTES [ENTRY]... | revoke], where \
    an entry is 'merge OWNER/REPO#N METHOD' or 'run-workflow OWNER/REPO FILE REF [INPUTS as JSON]'";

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

fn connect() -> Result<UnixStream, Box<dyn Error>> {
    let sock = env::var_os(SOCKET)
        .filter(|sock| !sock.is_empty())
        .ok_or(format!("GitHub is not available here ({SOCKET} is empty)"))?;

    UnixStream::connect(sock).map_err(|e| format!("the filter cannot be reached: {e}").into())
}

fn serve() -> Result<(), Box<dyn Error>> {
    let conn = connect()?;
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

/// What asks the filter for what `words` say.
fn request(words: &[&str]) -> Result<Value, Box<dyn Error>> {
    match words {
        ["grant", mode, minutes, entries @ ..] => {
            let minutes: u32 = minutes.parse().map_err(|_| USAGE)?;

            Ok(json!({
                "grant": "request", "mode": mode, "minutes": minutes, "entries": entries,
            }))
        }
        ["revoke"] => Ok(json!({"grant": "revoke"})),
        _ => Err(USAGE.into()),
    }
}

fn ask(words: Vec<OsString>) -> Result<(), Box<dyn Error>> {
    let words: Vec<String> = words
        .into_iter()
        .map(OsString::into_string)
        .collect::<Result<_, _>>()
        .map_err(|_| "the arguments must be UTF-8")?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let request = request(&words)?;
    let mut conn = connect()?;
    let mut reply = String::new();

    conn.write_all(format!("{request}\n").as_bytes())?;
    // One line, since the filter keeps the connection open when it took the request for a message.
    BufReader::new(conn).read_line(&mut reply)?;

    let reply: Value =
        serde_json::from_str(&reply).map_err(|_| "the filter closed the connection")?;
    let error = &reply["error"];
    let reason = error.as_str().or_else(|| error["message"].as_str());

    match (reply["ok"].as_str(), reason) {
        (Some(text), _) => writeln!(io::stdout(), "{text}")?,
        (None, reason) => return Err(reason.unwrap_or("the filter sent no answer").into()),
    }

    Ok(())
}

fn main() {
    let words: Vec<OsString> = env::args_os().skip(1).collect();
    let (outcome, code) = if words.is_empty() {
        (serve(), 1)
    } else {
        (ask(words), NOT_RUN)
    };

    if let Err(e) = outcome {
        eprintln!("claude-github: {e}");
        process::exit(code);
    }
}
