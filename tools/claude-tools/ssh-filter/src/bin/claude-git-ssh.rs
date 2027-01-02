//! `GIT_SSH_COMMAND` in a Claude jail: hands git's ssh arguments, `GIT_PROTOCOL` and its stdin,
//! stdout and stderr to the git relay at `CLAUDE_SSH_FETCH_SOCK` and exits with the status of the
//! ssh the relay ran. When the relay declines or cannot be reached it runs `ssh` from `PATH` with
//! the same arguments.
//!
//! `claude-git-ssh --push-grant attended|away <minutes> (<host> <path> <branch> <pushes>|new)...`
//! asks the user to approve pushes in advance, where `new` stands for one push that creates the
//! branch, and `--push-grant revoke` ends that. With `away` every other push is refused. With
//! `attended` a push to a repository that is not listed or has no push left prompts. A push to a
//! repository with a push left that no such entry covers, such as one to another branch, a used-up
//! branch or a tag, is refused with the way to ask.
//!
//! Exit status: 0 approved or revoked, 1 denied, 2 malformed or not possible from this session, 3
//! undecided. 1 also stands for an `away` grant that exists already, and for a grant that was
//! revoked meanwhile or cannot be written or revoked.

use std::env;
use std::ffi::OsString;
use std::io::{self, IoSlice, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{self, Command};

use host_service::{DECLINED, EXIT, PUSH_GRANT};
use nix::sys::socket::{ControlMessage, MsgFlags, sendmsg};

enum Reply {
    Declined,
    Exit(i32, String),
    // A relay that ends without an answer may have run ssh on this stdio already.
    Lost,
}

fn main() {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    let control = args.first().is_some_and(|arg| arg == PUSH_GRANT);

    match relay(&args) {
        Some(Reply::Exit(code, said)) => {
            if !said.is_empty() {
                // Without a stderr the exit code is all that is left to say.
                let _ = writeln!(io::stderr(), "{said}");
            }

            process::exit(code)
        }
        _ if control => {
            eprintln!("claude-git-ssh: the git relay did not answer; no push can be approved here");
            process::exit(2);
        }
        Some(Reply::Lost) => process::exit(255),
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

    Some(answer(&mut conn).unwrap_or(Reply::Lost))
}

fn answer(conn: &mut UnixStream) -> io::Result<Reply> {
    let mut tag = [0];
    let mut code = [0; 4];
    let mut said = String::new();

    conn.read_exact(&mut tag)?;

    if tag == [DECLINED] {
        return Ok(Reply::Declined);
    }

    conn.read_exact(&mut code)?;

    if tag != [EXIT] {
        return Ok(Reply::Lost);
    }

    // The status counts even when the message is cut off.
    let _ = conn.read_to_string(&mut said);

    Ok(Reply::Exit(i32::from_be_bytes(code), said))
}
