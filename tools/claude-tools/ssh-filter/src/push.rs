//! What a client of `git-receive-pack` asks the server to change: the commands it sends before
//! the pack.

use std::io::{self, Read};
use std::str;

use host_service::printable;

const FLUSH: &[u8] = b"0000";
// Git allows 65520; one update with every capability below needs about 300.
const MAX_LINE: usize = 1024;

/// The move of `branch` from commit `old` to commit `new`.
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

        (is_commit(old)
            && is_commit(new)
            && is_branch(branch)
            && capabilities.split(' ').all(is_capability))
        .then(|| Self {
            old: old.into(),
            new: new.into(),
            branch: branch.into(),
        })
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
    /// Fails when `client` ends early or sends anything but the update of one existing branch,
    /// with capabilities that change nothing about what the server does with it.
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

// All zeros stand for a branch that does not exist: the push would create or delete it.
fn is_commit(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit()) && id.bytes().any(|b| b != b'0')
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
            (ZERO, NEW),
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
