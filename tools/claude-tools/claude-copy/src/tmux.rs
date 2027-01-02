//! The tmux server the popup runs in, and the one whose terminal takes the copied text.

use std::cmp::Reverse;
use std::env;
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::str;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use host_service::CLAUDE_NAME;
use nix::sys::memfd::{MFdFlags, memfd_create};
use nix::unistd::geteuid;

use crate::clean::Clean;

// The environment variable of a tmux client that names the server its own terminal belongs to.
const OUTER: &[u8] = b"CLAUDE_COPY_TMUX=";
const MAX_ENVIRON: u64 = 4 * 1024 * 1024;
const MAX_LIST: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);

/// The name of the session in whose pane the process `pane` runs.
///
/// # Errors
///
/// Fails when the popup's server does not know that pane or does not answer.
pub(crate) fn session_name(tmux: &Path, pane: u32) -> Result<String> {
    let format = format!(
        "#{{pane_pid}} #{{s/\n/?/:#{{?{CLAUDE_NAME},#{{{CLAUDE_NAME}}},#{{session_name}}}}}}"
    );
    let panes = list(tmux, &own_server()?, &["list-panes", "-a", "-F", &format])?;

    panes
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find(|(pid, _)| *pid == pane.to_string())
        .map(|(_, name)| name.to_owned())
        .context("the session's pane is gone")
}

/// Copies `text` to the clipboard of the terminal of the popup's client with the process id
/// `client`, or to that of the outer server when the client runs in one.
///
/// # Errors
///
/// Fails when the server or the client is not found or tmux fails.
pub(crate) fn copy(tmux: &Path, client: u32, text: &Clean) -> Result<()> {
    let mut environ = Vec::new();

    File::open(format!("/proc/{client}/environ"))
        .and_then(|file| file.take(MAX_ENVIRON).read_to_end(&mut environ))
        .context("the environment of the tmux client cannot be read")?;

    let own = own_server()?;
    // Asked after the read, so what was read is not of a later process with the same id.
    let name = client_name(tmux, &own, Some(client))?;

    if let Some(outer) = outer_server(&environ) {
        let outer = server_socket(outer)?;

        load(tmux, &outer, &client_name(tmux, &outer, None)?, text)
    } else {
        load(tmux, &own, &name, text)
    }
}

fn client_name(tmux: &Path, socket: &Path, pid: Option<u32>) -> Result<String> {
    let format = "#{client_activity} #{client_pid} #{client_name}";
    let clients = list(tmux, socket, &["list-clients", "-F", format])?;

    pick(&clients, pid)
        .map(String::from)
        .context("the terminal's tmux client is gone")
}

fn list(tmux: &Path, socket: &Path, args: &[&str]) -> Result<String> {
    let (status, out) = host_service::wait(
        on_server(tmux, socket).args(args),
        Instant::now() + TIMEOUT,
        MAX_LIST,
    )
    .context("tmux does not answer")?;

    ensure!(status.success(), "tmux refuses to answer");

    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn load(tmux: &Path, socket: &Path, client: &str, text: &Clean) -> Result<()> {
    let mut file = File::from(memfd_create("claude-copy", MFdFlags::MFD_CLOEXEC)?);

    file.write_all(text.text().as_bytes())?;
    file.rewind()?;

    let (status, _) = host_service::wait_fed(
        on_server(tmux, socket).args(["load-buffer", "-w", "-t", client, "-"]),
        file,
        Instant::now() + TIMEOUT,
        0,
    )
    .context("tmux does not take the text")?;

    ensure!(status.success(), "tmux refuses the text");

    Ok(())
}

fn on_server(tmux: &Path, socket: &Path) -> Command {
    let mut command = Command::new(tmux);

    command
        .args(["-uN", "-S"])
        .arg(socket)
        .stderr(Stdio::null());
    command
}

fn own_server() -> Result<PathBuf> {
    server_socket(env::var_os("TMUX").context("TMUX is not set")?.as_bytes())
}

fn outer_server(environ: &[u8]) -> Option<&[u8]> {
    environ
        .split(|&b| b == 0)
        .find_map(|entry| entry.strip_prefix(OUTER))
}

// The socket of this user that `value` names in the format of `TMUX`.
fn server_socket(value: &[u8]) -> Result<PathBuf> {
    let path = socket_path(value).context("the tmux server is not named as tmux does it")?;
    let meta = fs::symlink_metadata(path).context("the tmux server is gone")?;

    ensure!(
        meta.file_type().is_socket() && meta.uid() == geteuid().as_raw(),
        "the tmux server's socket is refused"
    );

    Ok(path.to_owned())
}

fn socket_path(value: &[u8]) -> Option<&Path> {
    let value = str::from_utf8(value).ok()?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let [path, pid, session] = value.split(',').collect::<Vec<_>>()[..] else {
        return None;
    };
    let path = Some(path)
        .filter(|path| host_service::printable(path.as_bytes()))
        .map(Path::new)?;
    let direct = path.is_absolute() && path.components().all(|part| part != Component::ParentDir);

    (direct && digits(pid) && digits(session)).then_some(path)
}

// The name of the client with the process id `pid`, or else of the one used last.
fn pick(clients: &str, pid: Option<u32>) -> Option<&str> {
    clients
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, ' ');
            let activity: u64 = fields.next()?.parse().ok()?;
            let client: u32 = fields.next()?.parse().ok()?;

            Some((activity, client, fields.next()?))
        })
        .filter(|(_, client, _)| pid.is_none_or(|pid| pid == *client))
        .min_by_key(|(activity, _, _)| Reverse(*activity))
        .map(|(_, _, name)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outer_server_is_read_from_the_client_environment() {
        let environ =
            b"HOME=/h\0XCLAUDE_COPY_TMUX=/x,1,1\0CLAUDE_COPY_TMUX=/run/a.sock,12,0\0A=b\0";

        assert_eq!(outer_server(environ), Some(&b"/run/a.sock,12,0"[..]));
        assert_eq!(outer_server(b"HOME=/h\0TMUX=/run/a.sock,12,0\0"), None);
        assert_eq!(outer_server(b""), None);
    }

    #[test]
    fn socket_path_takes_only_the_format_of_tmux() {
        assert_eq!(
            socket_path(b"/run/user/1000/a b.sock,12,0"),
            Some(Path::new("/run/user/1000/a b.sock"))
        );

        for value in [
            &b""[..],
            b"/run/a.sock",
            b"/run/a.sock,12",
            b"/run/a.sock,12,",
            b"/run/a.sock,-1,0",
            b"/run/a.sock,12,0,1",
            b"run/a.sock,12,0",
            b"/run/../a.sock,12,0",
            b"/run/a\x1b[2J,12,0",
            b"/run/\xff,12,0",
            b",12,0",
        ] {
            assert_eq!(socket_path(value), None, "{value:?}");
        }
    }

    #[test]
    fn server_socket_refuses_what_is_no_socket() {
        assert!(server_socket(b"/dev/null,12,0").is_err());
        assert!(server_socket(b"/nonexistent/a.sock,12,0").is_err());
    }

    #[test]
    fn pick_goes_by_process_or_by_activity() {
        let clients = "5 10 /dev/pts/1\n9 11 /dev/pts/2\nx 1 /dev/pts/9\n7 12 /dev/pts/3\n";

        assert_eq!(pick(clients, Some(10)), Some("/dev/pts/1"));
        assert_eq!(pick(clients, None), Some("/dev/pts/2"));
        assert_eq!(pick(clients, Some(1)), None);
        assert_eq!(pick("", None), None);
    }
}
