//! `GIT_SSH_COMMAND` in a Claude jail: hands git's ssh arguments, `GIT_PROTOCOL` and its stdin,
//! stdout and stderr to the read relay at `CLAUDE_SSH_FETCH_SOCK` and exits with the status of
//! the ssh the relay ran. When the relay declines or cannot be reached it runs `ssh` from `PATH`
//! with the same arguments.

use std::env;
use std::ffi::OsString;
use std::io::{IoSlice, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{self, Command};

use host_service::{DECLINED, EXIT};
use nix::sys::socket::{ControlMessage, MsgFlags, sendmsg};

enum Reply {
    Declined,
    Exit(i32),
}

fn main() {
    let args: Vec<OsString> = env::args_os().skip(1).collect();

    match relay(&args) {
        Some(Reply::Exit(code)) => process::exit(code),
        Some(Reply::Declined) | None => {
            let e = Command::new("ssh").args(&args).exec();

            eprintln!("claude-git-ssh: ssh: {e}");
            process::exit(255);
        }
    }
}

fn relay(args: &[OsString]) -> Option<Reply> {
    let socket = env::var_os("CLAUDE_SSH_FETCH_SOCK").filter(|socket| !socket.is_empty())?;
    let mut conn = UnixStream::connect(socket).ok()?;
    let mut body = env::var_os("GIT_PROTOCOL").unwrap_or_default().into_vec();

    body.push(0);

    for arg in args {
        body.extend(arg.as_bytes());
        body.push(0);
    }

    let message = [&u32::try_from(body.len()).ok()?.to_be_bytes()[..], &body].concat();
    let sent = sendmsg::<()>(
        conn.as_raw_fd(),
        &[IoSlice::new(&message)],
        &[ControlMessage::ScmRights(&[0, 1, 2])],
        MsgFlags::empty(),
        None,
    )
    .ok()?;

    conn.write_all(&message[sent..]).ok()?;

    let mut reply = [0; 5];

    // A relay that ends without an answer may have run ssh on this stdio already.
    Some(match conn.read_exact(&mut reply[..1]) {
        Ok(()) if reply[0] == DECLINED => Reply::Declined,
        Ok(()) if reply[0] == EXIT && conn.read_exact(&mut reply[1..]).is_ok() => Reply::Exit(
            i32::from_be_bytes(reply[1..].try_into().expect("four bytes")),
        ),
        _ => Reply::Exit(255),
    })
}
