//! The processes behind an agent connection, as the host prompt shows them: the command lines
//! of the nearest processes in the jail unit and the reason they state in `CLAUDE_SSH_REASON`.
//! Also whether the nearest one is `ssh`, by its command line or by its process name.

use std::fs::File;
use std::os::unix::net::UnixStream;
use std::path::Path;

use nix::sys::socket::getsockopt;
use nix::sys::socket::sockopt::PeerCredentials;

/// The widest line the prompt text may have: the terminal prompt draws 74 columns of text at
/// 80, and zenity is told not to wrap.
pub(crate) const ROW: usize = 74;
const MAX_READ: u64 = 128 << 10;
const MAX_DEPTH: usize = 32;
const SHOWN: usize = 4;
const REASON_LENGTH: usize = 64;
const REASON: &[u8] = b"CLAUDE_SSH_REASON=";
const HEADING: &str = "Written by the session, not checked; only <bracketed> text is the host's:";

/// The text of a prompt for the peer of `conn`: the host's `sentence` in rows of `ROW`, then
/// the session's block from the processes of `<unit>.service` in the proc filesystem at `proc`.
pub(crate) fn text(sentence: &str, conn: &UnixStream, proc: &Path, unit: &str) -> String {
    format!(
        "{}\n{}",
        wrap(sentence),
        describe(proc, peer_pid(conn), unit)
    )
}

/// Whether the peer of `conn` is a process of `<unit>.service` whose command is `ssh`, by name or
/// by path. The session can forge the name; a container's request comes from the docker client.
pub(crate) fn is_ssh(conn: &UnixStream, proc: &Path, unit: &str) -> bool {
    let Ok(dir) = File::open(proc.join(peer_pid(conn).to_string())) else {
        return false;
    };

    in_unit(&dir, unit)
        && read(&dir, "cmdline").is_some_and(|(cmdline, _)| {
            cmdline
                .split(|&b| b == 0)
                .next()
                .and_then(|command| command.rsplit(|&b| b == b'/').next())
                == Some(b"ssh")
        })
}

/// Whether the peer of `conn` may be `ssh` by its process name, which counts when it cannot be
/// read. Its command line will not do: a shared connection's master shows `ssh: <socket> [mux]`.
pub(crate) fn may_be_ssh(conn: &UnixStream, proc: &Path) -> bool {
    File::open(proc.join(peer_pid(conn).to_string()))
        .ok()
        .and_then(|dir| read(&dir, "comm"))
        .is_none_or(|(name, _)| name == b"ssh\n")
}

fn peer_pid(conn: &UnixStream) -> i32 {
    getsockopt(conn, PeerCredentials).map_or(0, |peer| peer.pid())
}

fn in_unit(dir: &File, unit: &str) -> bool {
    let service = format!("/{unit}.service");

    read(dir, "cgroup").is_some_and(|(cgroup, _)| {
        cgroup
            .split(|&b| b == b'\n')
            .filter_map(|line| line.strip_prefix(b"0::"))
            .any(|path| path.ends_with(service.as_bytes()))
    })
}

// The first command line is the peer's and each next one its parent's.
fn walk_parents(proc: &Path, mut pid: i32, unit: &str) -> (Vec<(String, bool)>, Option<String>) {
    let mut seen = Vec::new();
    let mut commands = Vec::new();
    let mut reason: Option<String> = None;

    while pid > 0 && seen.len() < MAX_DEPTH && !seen.contains(&pid) {
        if commands.len() == SHOWN && reason.is_some() {
            break;
        }

        seen.push(pid);

        // Every read goes through this handle, so all of them come from the process that passed
        // the cgroup test, or fail once it has exited, even if its pid is reused.
        let Ok(dir) = File::open(proc.join(pid.to_string())) else {
            break;
        };

        if !in_unit(&dir, unit) {
            break;
        }

        if commands.len() < SHOWN {
            let Some((cmdline, more)) = read(&dir, "cmdline") else {
                break;
            };
            let args: Vec<u8> = cmdline
                .iter()
                .map(|&b| if b == 0 { b' ' } else { b })
                .collect();

            commands.push((printable(&args).trim().to_string(), more));
        }

        // A process whose environment was cleared or is hidden leaves the reason to its parents.
        if reason.is_none() {
            reason = read(&dir, "environ").and_then(|(environ, _)| {
                environ
                    .split(|&b| b == 0)
                    .find_map(|var| var.strip_prefix(REASON))
                    .map(|value| {
                        let cut: String = printable(value)
                            .trim()
                            .chars()
                            .take(REASON_LENGTH)
                            .collect();
                        cut.trim_end().to_string()
                    })
            });
        }

        let Some(parent) = read(&dir, "stat").and_then(|(stat, _)| parent(&stat)) else {
            break;
        };

        pid = parent;
    }

    (commands, reason)
}

fn describe(proc: &Path, pid: i32, unit: &str) -> String {
    let (commands, reason) = walk_parents(proc, pid, unit);
    let reason = match reason {
        Some(reason) if !reason.is_empty() => reason,
        _ => "<none stated: decide from the command lines below>".to_string(),
    };
    let mut lines = vec![HEADING.to_string(), format!("<reason> {reason}")];

    for (i, (command, more)) in commands.iter().enumerate() {
        let label = if i == 0 { "<command> " } else { "<parent> " };

        lines.push(format!("{label}{}", cut(command, ROW - label.len(), *more)));
    }

    if commands.is_empty() {
        lines.push("<command> <none found in the jail>".to_string());
    }

    lines.join("\n")
}

fn read(dir: &File, name: &str) -> Option<(Vec<u8>, bool)> {
    use std::io::Read;
    use std::os::fd::AsRawFd;

    let file = File::open(format!("/proc/self/fd/{}/{name}", dir.as_raw_fd())).ok()?;
    let mut bytes = Vec::new();

    file.take(MAX_READ + 1).read_to_end(&mut bytes).ok()?;

    let more = bytes.len() as u64 > MAX_READ;

    bytes.truncate(MAX_READ as usize);

    Some((bytes, more))
}

// The command name in parentheses may itself hold spaces and parentheses.
fn parent(stat: &[u8]) -> Option<i32> {
    let close = stat.iter().rposition(|&b| b == b')')?;
    let fields = std::str::from_utf8(&stat[close + 1..]).ok()?;

    fields.split_whitespace().nth(1)?.parse().ok()
}

/// `bytes` with printable ASCII kept, every other byte and `<`, `>` and `&` as `?`, and runs
/// of spaces as one, so the text can neither break a line nor pass for the host's.
pub(crate) fn printable(bytes: &[u8]) -> String {
    let mut text = String::new();

    for &b in bytes {
        let c = if (b' '..=b'~').contains(&b) && !b"<>&".contains(&b) {
            char::from(b)
        } else {
            '?'
        };

        if c != ' ' || !text.ends_with(' ') {
            text.push(c);
        }
    }

    text
}

/// `text`, which must be ASCII, cut to `room` characters around a host-written count of what
/// was left out; `more` means it was read only in part, shown as `<more cut>` if it fits.
pub(crate) fn cut(text: &str, room: usize, more: bool) -> String {
    if text.len() <= room && !more {
        return text.to_string();
    }

    if more && text.len() + " <more cut>".len() <= room {
        return format!("{text} <more cut>").trim_start().to_string();
    }

    let plus = if more { "+" } else { "" };
    let keep = room
        .saturating_sub(format!(" <{}{plus} cut> ", text.len()).len())
        .min(text.len().saturating_sub(1));
    let head = text[..keep - keep / 2].trim_end();
    let tail = text[text.len() - keep / 2..].trim_start();

    format!(
        "{head} <{}{plus} cut> {tail}",
        text.len() - head.len() - tail.len()
    )
}

fn wrap(text: &str) -> String {
    let mut rows: Vec<Vec<char>> = Vec::new();

    for word in text.split(' ') {
        let word: Vec<char> = word.chars().collect();

        match rows.last_mut() {
            Some(row) if row.len() + 1 + word.len() <= ROW => {
                row.push(' ');
                row.extend(word);
            }
            _ => rows.extend(word.chunks(ROW).map(<[char]>::to_vec)),
        }
    }

    rows.iter()
        .map(String::from_iter)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;
    use std::path::PathBuf;

    use test_support::unique;

    use super::*;

    pub(crate) const UNIT: &str = "claude-jail-7";
    pub(crate) const INSIDE: &str =
        "0::/user.slice/user-1000.slice/user@1000.service/claude.slice/claude-jail-7.service\n";

    pub(crate) struct Proc(pub(crate) PathBuf);

    impl Proc {
        pub(crate) fn new() -> Self {
            let dir = std::env::temp_dir().join(unique("ssh-filter-peer"));

            // A run that died before its drop may have left it, under a pid now reused.
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir(&dir).unwrap();

            Self(dir)
        }

        pub(crate) fn add(
            &self,
            pid: i32,
            ppid: i32,
            cgroup: &str,
            cmdline: &[u8],
            environ: &[u8],
        ) {
            let dir = self.0.join(pid.to_string());

            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("cgroup"), cgroup).unwrap();
            fs::write(dir.join("cmdline"), cmdline).unwrap();
            fs::write(dir.join("environ"), environ).unwrap();
            fs::write(dir.join("stat"), format!("{pid} (a) b) S {ppid} 1 1 0")).unwrap();
        }

        pub(crate) fn name(&self, pid: i32, name: &str) {
            fs::write(self.0.join(format!("{pid}/comm")), format!("{name}\n")).unwrap();
        }

        fn chain(&self, length: i32) {
            for pid in 1..=length {
                self.add(
                    pid,
                    pid + 1,
                    INSIDE,
                    format!("p{pid}\0-x\0").as_bytes(),
                    b"",
                );
            }
        }

        fn describe(&self, pid: i32) -> String {
            describe(&self.0, pid, UNIT)
        }
    }

    impl Drop for Proc {
        fn drop(&mut self) {
            // A panic here would abort a test that is already failing; a leftover is harmless.
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn block(rows: &[&str]) -> String {
        [HEADING]
            .iter()
            .chain(rows)
            .copied()
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn chain_runs_from_the_peer_up_and_shows_four() {
        let proc = Proc::new();

        proc.chain(6);
        assert_eq!(
            proc.describe(1),
            block(&[
                "<reason> <none stated: decide from the command lines below>",
                "<command> p1 -x",
                "<parent> p2 -x",
                "<parent> p3 -x",
                "<parent> p4 -x",
            ])
        );
        assert_eq!(
            proc.describe(5),
            block(&[
                "<reason> <none stated: decide from the command lines below>",
                "<command> p5 -x",
                "<parent> p6 -x"
            ])
        );
    }

    #[test]
    fn walk_stops_at_a_foreign_cgroup() {
        let proc = Proc::new();

        proc.chain(2);
        for (pid, cgroup) in [
            (
                3,
                "0::/user.slice/user-1000.slice/user@1000.service/init.scope\n",
            ),
            (4, "0::/claude.slice/claude-jail-7.service/sub\n"),
            (5, "0::/claude.slice/xclaude-jail-7.service\n"),
            (6, "0::/claude.slice/claude-jail-77.service\n"),
            (7, "1:name=systemd:/claude.slice/claude-jail-7.service\n"),
        ] {
            proc.add(pid, 1, cgroup, b"foreign\0", b"CLAUDE_SSH_REASON=foreign\0");
            fs::write(proc.0.join("2/stat"), format!("2 (a) S {pid} 1")).unwrap();
            assert_eq!(
                proc.describe(1),
                block(&[
                    "<reason> <none stated: decide from the command lines below>",
                    "<command> p1 -x",
                    "<parent> p2 -x"
                ]),
                "{cgroup}"
            );
            assert_eq!(
                proc.describe(pid),
                block(&[
                    "<reason> <none stated: decide from the command lines below>",
                    "<command> <none found in the jail>"
                ])
            );
        }
    }

    #[test]
    fn missing_pid_shows_what_was_found() {
        let proc = Proc::new();

        proc.chain(2);
        let shown = proc.describe(9);

        assert_eq!(
            shown,
            block(&[
                "<reason> <none stated: decide from the command lines below>",
                "<command> <none found in the jail>"
            ])
        );
        assert!(shown.lines().all(|line| line.len() <= ROW), "{shown}");
        assert_eq!(
            proc.describe(0),
            block(&[
                "<reason> <none stated: decide from the command lines below>",
                "<command> <none found in the jail>"
            ])
        );
        fs::remove_file(proc.0.join("2/cmdline")).unwrap();
        assert_eq!(
            proc.describe(1),
            block(&[
                "<reason> <none stated: decide from the command lines below>",
                "<command> p1 -x"
            ])
        );
    }

    #[test]
    fn parent_cycle_ends_the_walk() {
        let proc = Proc::new();

        proc.add(1, 2, INSIDE, b"a\0", b"");
        proc.add(2, 1, INSIDE, b"b\0", b"");
        proc.add(3, 3, INSIDE, b"c\0", b"");
        assert_eq!(
            proc.describe(1),
            block(&[
                "<reason> <none stated: decide from the command lines below>",
                "<command> a",
                "<parent> b"
            ])
        );
        assert_eq!(
            proc.describe(3),
            block(&[
                "<reason> <none stated: decide from the command lines below>",
                "<command> c"
            ])
        );
    }

    #[test]
    fn nearest_reason_wins_even_above_the_four_shown() {
        let proc = Proc::new();

        proc.chain(7);
        fs::write(proc.0.join("6/environ"), b"A=1\0CLAUDE_SSH_REASON=far\0").unwrap();
        fs::write(proc.0.join("7/environ"), b"CLAUDE_SSH_REASON=farther\0").unwrap();
        assert!(proc.describe(1).contains("\n<reason> far\n"));
        fs::write(proc.0.join("2/environ"), b"CLAUDE_SSH_REASON=near\0").unwrap();
        assert!(proc.describe(1).contains("\n<reason> near\n"));
        fs::write(proc.0.join("1/environ"), b"CLAUDE_SSH_REASON=\0").unwrap();
        assert!(
            proc.describe(1)
                .contains("\n<reason> <none stated: decide from the command lines below>\n")
        );
        fs::write(
            proc.0.join("1/environ"),
            format!("CLAUDE_SSH_REASON={}\0", "r".repeat(100)),
        )
        .unwrap();
        assert!(
            proc.describe(1)
                .contains(&format!("\n<reason> {}\n", "r".repeat(64)))
        );
    }

    #[test]
    fn reason_cut_on_a_space_has_no_trailing_blank() {
        let proc = Proc::new();

        proc.chain(1);
        let value = format!("{} tail", "r".repeat(63));
        fs::write(
            proc.0.join("1/environ"),
            format!("CLAUDE_SSH_REASON={value}\0"),
        )
        .unwrap();
        assert!(
            proc.describe(1)
                .contains(&format!("\n<reason> {}\n", "r".repeat(63)))
        );
    }

    #[test]
    fn session_text_keeps_printable_ascii_only() {
        assert_eq!(printable(b"<b>a&b</b>"), "?b?a?b?/b?");
        assert_eq!(printable(b"a\nb\r\tc\x1b[31m\x7f"), "a?b??c?[31m?");
        assert_eq!(printable("é😀".as_bytes()), "??????");
        assert_eq!(printable(b"a    b  \0 c"), "a b ? c");

        let proc = Proc::new();

        proc.add(
            1,
            0,
            INSIDE,
            b"git\0\0fetch\0  origin\n\0",
            b"CLAUDE_SSH_REASON=x <y>\nz\0",
        );
        assert_eq!(
            proc.describe(1),
            block(&["<reason> x ?y??z", "<command> git fetch origin?"])
        );
    }

    #[test]
    fn long_commands_are_cut_with_the_count() {
        let text = format!("{}{}", "a".repeat(50), "b".repeat(50));

        assert_eq!(cut("abc", 3, false), "abc");
        assert_eq!(
            cut(&text, 30, false),
            format!("{} <81 cut> {}", "a".repeat(10), "b".repeat(9))
        );
        assert_eq!(cut("abc", 20, true), "abc <more cut>");
        assert_eq!(cut("", 20, true), "<more cut>");
        assert_eq!(cut("abc", 13, true), "a <1+ cut> c");
        assert_eq!(
            cut(&format!("aaaaa {} ccccc", "b".repeat(20)), 22, false),
            "aaaaa <22 cut> ccccc"
        );
        assert_eq!(
            cut(&format!("aaaaa {} ccccc", "b".repeat(10)), 23, true),
            "aaaaa <12+ cut> ccccc"
        );

        let proc = Proc::new();

        proc.add(1, 0, INSIDE, &vec![b'x'; 200 << 10], b"");
        let shown = proc.describe(1);
        let row = shown.lines().last().unwrap();

        assert!(row.contains(" <131023+ cut> "), "{row}");
        assert_eq!(row.len(), ROW);
    }

    #[test]
    fn sentence_breaks_only_at_spaces_unless_a_word_is_wider_than_a_row() {
        let fingerprint = format!("SHA256:{}", "k".repeat(43));

        for n in 1..=2 * ROW {
            let text = format!("{} {fingerprint} end", "x".repeat(n));
            let rows = wrap(&text);

            assert!(
                rows.lines()
                    .any(|row| row.split(' ').any(|word| word == fingerprint)),
                "{rows}"
            );
            assert!(rows.lines().all(|row| row.len() <= ROW), "{rows}");
            assert_eq!(rows.replace("x\nx", "xx").replace('\n', " "), text);
        }

        assert_eq!(
            wrap(&format!("a {} b", "y".repeat(100))),
            format!("a\n{}\n{} b", "y".repeat(ROW), "y".repeat(100 - ROW))
        );
    }

    #[test]
    fn worst_case_fits_an_80_by_24_prompt() {
        let proc = Proc::new();
        let peer = std::process::id() as i32;
        let wide = [b"<&>\xff".repeat(40_000), vec![b'w'; 70]].concat();
        let environ = format!("CLAUDE_SSH_REASON={}\0", "&".repeat(300));

        for pid in peer..peer + 8 {
            proc.add(
                pid,
                pid + 1,
                INSIDE,
                &wide[..wide.len() - (pid - peer) as usize],
                environ.as_bytes(),
            );
        }

        let root = cut(&printable(&[b'/'; 4096]), ROW, false);
        let sentence = format!(
            "Claude jail claude-jail-4194304 in {root} asks to use SSH key SHA256:{} to log in as \
             user git on git.example-company.com, [git.example-company.com]:2222, \
             mirror.example-company.com (host key SHA256:{}).",
            "k".repeat(43),
            "h".repeat(43)
        );
        let (conn, _peer) = UnixStream::pair().unwrap();
        let text = text(&sentence, &conn, &proc.0, UNIT);

        assert!(text.lines().all(|line| line.len() <= ROW), "{text}");
        assert_eq!(text.lines().count(), wrap(&sentence).lines().count() + 6);

        // An origin title and a blank, the text, a blank, three choices and the key hint, then
        // the countdown and the wait line, inside the border's 22 rows.
        assert!(2 + text.lines().count() + 1 + 3 + 1 + 2 <= 22, "{text}");
    }
}
