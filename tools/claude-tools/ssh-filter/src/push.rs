//! A push between the client in the jail and the ssh that the relay runs for it: the commands the
//! client sends before the pack, and the pipes both go through.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::process::{ChildStdin, Stdio};
use std::str;

use host_service::printable;
use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

use crate::filter::{Decision, clean};
use crate::grant::{Grants, Mode};
use crate::relay::{NOT_APPROVED, Relay, Remote, end, wait};

const FLUSH: &[u8] = b"0000";
// Git allows 65520; one update with every capability below needs about 300.
const MAX_LINE: usize = 1024;
// In milliseconds. A push without traffic outlives its grant by at most this.
const GRANT_POLL: u16 = 500;

/// The move of `branch` from commit `old`, all zeros when the push creates it, to commit `new`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Update {
    pub(crate) old: String,
    pub(crate) new: String,
    pub(crate) branch: String,
}

impl Update {
    fn parse(line: &str) -> Option<Self> {
        let (command, capabilities) = line.split_once('\0').unwrap_or((line, ""));
        let fields: Vec<&str> = command.split(' ').collect();
        let [old, new, name] = fields[..] else {
            return None;
        };
        let branch = name.strip_prefix("refs/heads/")?;

        (is_id(old)
            && is_commit(new)
            && is_branch(branch)
            && capabilities.split(' ').all(is_capability))
        .then(|| Self {
            old: old.into(),
            new: new.into(),
            branch: branch.into(),
        })
    }

    fn creates(&self) -> bool {
        !is_commit(&self.old)
    }
}

/// The command section of a push: at most one update, and its bytes as the client sent them.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Commands {
    /// `None` for a dry run or when there is nothing to push.
    pub(crate) update: Option<Update>,
    pub(crate) raw: Vec<u8>,
}

impl Commands {
    /// Reads the section from `client` and nothing after the flush packet that ends it.
    ///
    /// # Errors
    ///
    /// Fails when `client` ends early or sends anything but the creation or update of one
    /// branch, with capabilities that change nothing about what the server does with it.
    pub(crate) fn read(mut client: impl Read) -> io::Result<Self> {
        let mut raw = vec![0; FLUSH.len()];

        client.read_exact(&mut raw)?;

        if raw == FLUSH {
            return Ok(Self { update: None, raw });
        }

        let length = line_length(&raw).ok_or_else(|| refused("bad packet length"))?;

        raw.resize(length, 0);
        client.read_exact(&mut raw[FLUSH.len()..])?;

        let update = str::from_utf8(&raw[FLUSH.len()..])
            .ok()
            .and_then(Update::parse)
            .ok_or_else(|| refused("not a plain update of a branch"))?;
        let mut end = [0; FLUSH.len()];

        client.read_exact(&mut end)?;

        if end != FLUSH {
            return Err(refused("more than one command"));
        }

        raw.extend(end);

        Ok(Self {
            update: Some(update),
            raw,
        })
    }
}

/// The client's end and ssh's end of a push. Waiting on either ends with an error once the client
/// has left, [`ConnectionAborted`], ssh takes no more input, [`BrokenPipe`], or the grant ended.
///
/// [`ConnectionAborted`]: io::ErrorKind::ConnectionAborted
/// [`BrokenPipe`]: io::ErrorKind::BrokenPipe
pub(crate) struct Pipes<'a> {
    conn: &'a UnixStream,
    client: File,
    ssh: File,
    granted: &'a dyn Fn() -> io::Result<()>,
}

impl<'a> Pipes<'a> {
    /// The pipes of the client of `conn`, whose stdin is `client`, and of the ssh with `ssh`, for
    /// as long as `granted` succeeds.
    ///
    /// # Errors
    ///
    /// Fails when `ssh` cannot be made nonblocking.
    pub(crate) fn new(
        conn: &'a UnixStream,
        client: File,
        ssh: ChildStdin,
        granted: &'a dyn Fn() -> io::Result<()>,
    ) -> io::Result<Self> {
        let ssh = File::from(OwnedFd::from(ssh));

        fcntl(&ssh, FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;

        Ok(Self {
            conn,
            client,
            ssh,
            granted,
        })
    }

    /// Sends `commands` to ssh and, when they hold an update, all that the client sends after them.
    ///
    /// # Errors
    ///
    /// Fails when the client leaves, ssh takes no more input, the grant ends or a pipe fails.
    pub(crate) fn forward(&self, commands: &Commands) -> io::Result<()> {
        let (mut client, mut ssh) = (self, self);

        ssh.write_all(&commands.raw)?;

        if commands.update.is_some() {
            io::copy(&mut client, &mut ssh)?;
        }

        Ok(())
    }

    fn wait(&self, end: &File, events: PollFlags) -> io::Result<()> {
        // The client sends nothing on `conn`, and a pipe without a reader is always reported.
        let mut ends = [
            PollFd::new(self.conn.as_fd(), PollFlags::POLLIN),
            PollFd::new(self.ssh.as_fd(), PollFlags::empty()),
            PollFd::new(end.as_fd(), events),
        ];

        poll(&mut ends, PollTimeout::from(GRANT_POLL))?;

        if ends[0].any() != Some(false) {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }

        if ends[1].any() != Some(false) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }

        (self.granted)()
    }
}

impl Read for &Pipes<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            self.wait(&self.client, PollFlags::POLLIN)?;

            match (&self.client).read(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                read => return read,
            }
        }
    }
}

impl Write for &Pipes<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        loop {
            self.wait(&self.ssh, PollFlags::POLLOUT)?;

            match (&self.ssh).write(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                written => return written,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// Opened a second time, so that reading does not block here and still does for the processes in
// the jail that share `stdin`.
fn reopened(stdin: OwnedFd) -> io::Result<File> {
    let stdin = File::from(stdin);

    if !stdin.metadata()?.file_type().is_fifo() {
        return Err(io::Error::other("stdin is not a pipe"));
    }

    File::options()
        .read(true)
        .custom_flags(OFlag::O_NONBLOCK.bits())
        .open(format!("/proc/self/fd/{}", stdin.as_raw_fd()))
}

impl Relay {
    /// Runs the push to `remote` for the client of `conn` with its stdio when the grant covers it,
    /// and ends it once the grant is gone or expired, but not when its last push is spent. Returns
    /// the status and message for the client, or `None` once it has left.
    pub(crate) fn push(
        &'static self,
        conn: &UnixStream,
        remote: &Remote,
        grants: &Grants,
        mode: Mode,
        [stdin, stdout, stderr]: [OwnedFd; 3],
    ) -> Option<(i32, String)> {
        // Read from the file each time, since the filter of another session may have revoked.
        let granted = || grants.covers(&remote.known, remote.path);
        // No key listing in between: a wait for the vault could outlast the grant.
        let client = match granted().and_then(|()| reopened(stdin)) {
            Ok(client) => client,
            Err(e) => return Some(self.refuse_push(remote, grants, mode, &e)),
        };

        let mut child = match self.start(remote, [Stdio::piped(), stdout.into(), stderr.into()]) {
            Ok(child) => child,
            Err(status) => return Some((status, String::new())),
        };
        let ssh = child.stdin.take().expect("stdin is piped");
        let approved = Pipes::new(conn, client, ssh, &granted)
            .and_then(|pipes| Ok((self.approve(remote, grants, &pipes)?, pipes)));

        match approved {
            Ok((commands, pipes)) => {
                // It fails when the client, ssh or the grant ends, which wait() sees, or cuts off
                // the pack.
                let _ = pipes.forward(&commands);
            }
            // Nothing was sent. ssh sees the end of its input, as when git ends after a failed hook.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::BrokenPipe
                        | io::ErrorKind::UnexpectedEof
                ) => {}
            Err(e) => {
                end(child);

                return Some(self.refuse_push(remote, grants, mode, &e));
            }
        }

        match wait(conn, child, granted) {
            Ok(status) => Some((status, String::new())),
            Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => None,
            Err(e) => Some(self.refuse_push(remote, grants, mode, &e)),
        }
    }

    // The commands of a push that may go out, already counted.
    fn approve(&self, remote: &Remote, grants: &Grants, pipes: &Pipes) -> io::Result<Commands> {
        let commands = Commands::read(pipes)?;

        if let Some(update) = &commands.update {
            let detail = format!("{} {} {}", update.branch, update.old, update.new);

            grants
                .use_push(&remote.known, remote.path, &update.branch, update.creates())
                .map_err(|e| io::Error::other(format!("{detail}: {e}")))?;
            self.filter.note(
                "push",
                &remote.address(),
                &format!("{} {detail}", remote.path),
                Decision::Allowed,
            );
        }

        Ok(commands)
    }

    // `mode` is that at the start of the push, for when the grant is gone. Another one may have
    // replaced it since.
    fn refuse_push(
        &self,
        remote: &Remote,
        grants: &Grants,
        mode: Mode,
        reason: &io::Error,
    ) -> (i32, String) {
        let (decision, said) = match grants.mode().unwrap_or(mode) {
            Mode::Attended => (
                Decision::Refused,
                format!(
                    "not approved ahead: {reason}; repeat with CLAUDE_SSH_FETCH_SOCK= to ask the user"
                ),
            ),
            Mode::Away => (Decision::Away, NOT_APPROVED.into()),
        };

        self.filter.note(
            "push",
            &remote.address(),
            &format!("{} {reason}", clean(remote.path.as_bytes())),
            decision,
        );

        (1, said)
    }
}

/// Whether `branch` is a branch name that a push can be approved for.
pub(crate) fn is_branch(branch: &str) -> bool {
    branch.starts_with(|c: char| c.is_ascii_alphanumeric())
        && branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
        && !branch.contains("..")
}

// The length counts its own four digits, and those below 4 are special packets.
fn line_length(head: &[u8]) -> Option<usize> {
    // from_str_radix would take a sign.
    if !head.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }

    usize::from_str_radix(str::from_utf8(head).ok()?, 16)
        .ok()
        .filter(|length| (FLUSH.len()..=MAX_LINE).contains(length))
}

fn is_id(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

// All zeros stand for a branch that does not exist: the push would create or delete it.
fn is_commit(id: &str) -> bool {
    is_id(id) && id.bytes().any(|b| b != b'0')
}

fn is_capability(capability: &str) -> bool {
    matches!(
        capability,
        "" | "report-status"
            | "report-status-v2"
            | "side-band-64k"
            | "quiet"
            | "atomic"
            | "object-format=sha1"
    ) || capability
        .strip_prefix("agent=")
        .is_some_and(|agent| printable(agent.as_bytes()))
}

fn refused(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "1f0c3a5b7d9e1f0c3a5b7d9e1f0c3a5b7d9e1f0c";
    const NEW: &str = "abcdef0123456789abcdef0123456789abcdef01";
    const ZERO: &str = "0000000000000000000000000000000000000000";
    const SENT: &str =
        "\0 report-status-v2 side-band-64k quiet object-format=sha1 agent=git/2.56.1-Linux";

    fn packet(line: &str) -> String {
        format!("{:04x}{line}", line.len() + 4)
    }

    fn update(line: &str) -> io::Result<Commands> {
        Commands::read(format!("{}0000", packet(line)).as_bytes())
    }

    fn assert_refused(line: &str) {
        assert_eq!(
            update(line).unwrap_err().kind(),
            io::ErrorKind::InvalidData,
            "{line}"
        );
    }

    #[test]
    fn reads_what_git_sends_and_leaves_the_pack() {
        let section = format!("00b5{OLD} {NEW} refs/heads/main{SENT}0000");
        let sent = format!("{section}PACK");
        let mut client = sent.as_bytes();

        assert_eq!(
            Commands::read(&mut client).unwrap(),
            Commands {
                update: Some(Update {
                    old: OLD.into(),
                    new: NEW.into(),
                    branch: "main".into(),
                }),
                raw: section.into(),
            }
        );
        assert_eq!(client, b"PACK");
    }

    #[test]
    fn only_an_all_zero_old_id_creates_the_branch() {
        for (old, creates) in [(ZERO, true), (OLD, false)] {
            let line = format!("{old} {NEW} refs/heads/main{SENT}");

            assert_eq!(update(&line).unwrap().update.unwrap().creates(), creates);
        }
    }

    #[test]
    fn a_dry_run_has_no_update() {
        let mut client = &b"0000rest"[..];
        let commands = Commands::read(&mut client).unwrap();

        assert_eq!((commands.update, &*commands.raw), (None, FLUSH));
        assert_eq!(client, b"rest");
    }

    #[test]
    fn capabilities_outside_the_list_are_refused() {
        let line = format!("{OLD} {NEW} refs/heads/main");

        for capabilities in ["", "\0", "\0report-status atomic", "\0agent=a;b/1"] {
            assert!(update(&format!("{line}{capabilities}")).is_ok());
        }
        for capability in [
            "push-options",
            "push-cert=nonce",
            "delete-refs",
            "ofs-delta",
            "object-format=sha256",
            "session-id=x",
            "agent=a\tb",
            "agent=\u{e9}",
            "agent=git\n",
            "quiet\0push-options",
        ] {
            assert_refused(&format!("{line}\0 report-status {capability}"));
        }
    }

    #[test]
    fn anything_but_the_update_of_a_branch_is_refused() {
        for name in [
            "refs/tags/v1",
            "refs/heads/",
            "refs/heads/-x",
            "refs/heads/a..b",
            "refs/heads/a~b",
            "refs/heads/a b",
            "refs/heads/main\n",
            "refs/for/main",
            "main",
            "HEAD",
        ] {
            assert_refused(&format!("{OLD} {NEW} {name}{SENT}"));
        }
        for (old, new) in [
            (ZERO, ZERO),
            (OLD, ZERO),
            (&OLD[1..], NEW),
            (OLD, &format!("{NEW}0")),
            (OLD, &NEW.replace('a', "g")),
            (OLD, &"a".repeat(64)),
        ] {
            assert_refused(&format!("{old} {new} refs/heads/main{SENT}"));
        }
        for line in [
            "",
            &format!("shallow {OLD}"),
            &format!("push-cert{SENT}"),
            &format!("{OLD}  {NEW} refs/heads/main{SENT}"),
        ] {
            assert_refused(line);
        }
    }

    #[test]
    fn a_second_command_is_refused() {
        let first = packet(&format!("{OLD} {NEW} refs/heads/main{SENT}"));
        let second = packet(&format!("{OLD} {NEW} refs/heads/next"));

        for next in [&*second, "0001", "0002", "0004"] {
            let e = Commands::read(format!("{first}{next}0000").as_bytes()).unwrap_err();

            assert_eq!(e.to_string(), "more than one command", "{next}");
        }
    }

    #[test]
    fn a_bad_packet_length_is_refused() {
        for head in [
            "0001", "0002", "0003", "+0b5", "00g5", " 0b5", "0401", "fff0",
        ] {
            let sent = format!("{head}{}", "x".repeat(70_000));

            assert_eq!(
                Commands::read(sent.as_bytes()).unwrap_err().to_string(),
                "bad packet length",
                "{head}"
            );
        }

        let line = format!("{OLD} {NEW} refs/heads/main\0agent=");
        let longest = format!("{line}{}", "a".repeat(MAX_LINE - 4 - line.len()));

        assert!(update(&longest).is_ok());
        assert_refused(&format!("{longest}a"));
    }

    #[test]
    fn a_section_that_ends_early_is_refused() {
        let section = format!(
            "{}0000",
            packet(&format!("{OLD} {NEW} refs/heads/main{SENT}"))
        );

        for end in 0..section.len() {
            assert_eq!(
                Commands::read(&section.as_bytes()[..end])
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::UnexpectedEof,
                "{end}"
            );
        }
    }
}
