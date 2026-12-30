//! Which agent requests reach the upstream agent: key listings, and git signatures and logins
//! that are approved. Everything else is refused.

use std::io::{self, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use host_prompt::{Answer, Prompt};
use host_service::{Server, boottime, gone};
use sha2::{Digest, Sha256};

use crate::agent::{Kind, announces_forwarding, classify, login_name, sign_request};
use crate::grant::Grants;
use crate::peer;
use crate::unlock::Screen;
use crate::unlocking::Unlocking;

const MAX_MESSAGE: usize = 256 << 10;
const FAILURE: &[u8] = b"\x00\x00\x00\x01\x05";
pub(crate) const REQUEST_IDENTITIES: u8 = 11;
const SIGN_REQUEST: u8 = 13;
const WINDOW_BUTTON: &str = "--extra-button=Allow for 30 min";
// A row zenity wrapped would read as a row of its own.
pub(crate) const NO_WRAP: &str = "--no-wrap";
// Counted on the boot clock, so a closed lid does not stretch the window.
const WINDOW_LENGTH: Duration = Duration::from_secs(30 * 60);
// After a wait for the vault: enough to read a question that shows up to 1.5 s late, and less than
// the 30 s that a call of the session has beyond the wait.
const LEAST_TIME: Duration = Duration::from_secs(17);

#[derive(Clone, Copy)]
pub(crate) enum Decision {
    Allowed,
    Auto,
    WindowOpened,
    Window,
    Denied,
    Refused,
    NoTerminal,
    Launched,
    SpawnFailed,
    KeySeen,
    NoKeys,
    Deadline,
    Away,
    Empty,
}

impl Decision {
    fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Auto => "auto",
            Self::WindowOpened => "window-opened",
            Self::Window => "window",
            Self::Denied => "denied",
            Self::Refused => "refused",
            Self::NoTerminal => "no-terminal",
            Self::Launched => "launched",
            Self::SpawnFailed => "spawn-failed",
            Self::KeySeen => "key-seen",
            Self::NoKeys => "no-keys",
            Self::Deadline => "deadline",
            Self::Away => "away",
            Self::Empty => "empty",
        }
    }
}

pub(crate) struct Filter {
    pub(crate) auto: bool,
    pub(crate) window: Mutex<Option<(Duration, Vec<u8>)>>,
    pub(crate) upstream: PathBuf,
    pub(crate) unit: String,
    pub(crate) git_root: String,
    pub(crate) proc: PathBuf,
    pub(crate) prompt: Prompt,
    pub(crate) hosts: Vec<(Vec<u8>, String)>,
    pub(crate) unlock: Option<PathBuf>,
    pub(crate) unlock_timeout: Duration,
    pub(crate) screen: Option<Screen>,
    pub(crate) unlocking: Mutex<Unlocking>,
    pub(crate) grants: Option<Grants>,
}

impl Filter {
    pub(crate) fn note(&self, kind: &str, detail: &str, key: &str, decision: Decision) {
        let detail = if detail.is_empty() { "-" } else { detail };

        // A closed journal pipe must not take the filter down with it.
        let _ = writeln!(
            io::stdout().lock(),
            "{} {kind} {detail} {key} {}",
            self.unit,
            decision.as_str()
        );
    }

    /// Whether pushes were approved in advance, for a user who is away and answers no prompt.
    pub(crate) fn is_away(&self) -> bool {
        self.grants.as_ref().is_some_and(Grants::is_present)
    }

    fn refuse(&self, mut conn: &UnixStream, kind: &str, detail: &str) {
        self.note(kind, detail, "-", Decision::Refused);
        // The connection closes either way, so a failed write changes nothing.
        let _ = conn.write_all(FAILURE);
    }

    // `waited` is the deadline of the connection's wait for the vault, if it had one.
    fn answer(&self, conn: &UnixStream, body: &[u8], waited: Option<Duration>) -> Vec<u8> {
        if body[0] != SIGN_REQUEST {
            self.note(&format!("type-{}", body[0]), "-", "-", Decision::Refused);
            return FAILURE.to_vec();
        }

        let Ok((key, data)) = sign_request(&body[1..]) else {
            self.note("malformed", "-", "-", Decision::Refused);
            return FAILURE.to_vec();
        };
        let (kind, detail) = classify(data);
        let key_id = fingerprint(key);
        let time = waited.map_or(self.prompt.timeout(), |deadline| {
            deadline.saturating_sub(boottime()).max(LEAST_TIME)
        });
        let decision = self.decide(conn, key, kind, detail, time);
        let detail = match kind {
            Kind::Login(Some(host)) => format!("{}@{}", escaped(detail), fingerprint(host)),
            Kind::Login(None) => escaped(detail),
            Kind::Sshsig | Kind::Unknown => clean(detail),
        };

        self.note(kind.as_str(), &detail, &key_id, decision);

        if matches!(
            decision,
            Decision::Allowed | Decision::Auto | Decision::WindowOpened | Decision::Window
        ) {
            forward(&self.upstream, body)
        } else {
            FAILURE.to_vec()
        }
    }

    fn decide(
        &self,
        conn: &UnixStream,
        key: &[u8],
        kind: Kind<'_>,
        detail: &[u8],
        time: Duration,
    ) -> Decision {
        let place = format!(
            "Claude jail {} in {} asks to use SSH key {}",
            self.unit,
            self.git_root,
            fingerprint(key)
        );

        match (kind, detail) {
            // Git signs through ssh-keygen; what ssh itself asks to sign comes from a remote host.
            (Kind::Sshsig, _) if peer::may_be_ssh(conn, &self.proc) => Decision::Refused,
            (Kind::Sshsig, b"git") if self.auto => Decision::Auto,
            (Kind::Sshsig, b"git") if self.window_open(boottime(), key) => Decision::Window,
            (Kind::Sshsig, b"git") => {
                let text = format!("{place} for a git signature.");

                self.ask(conn, Some(key), &text, time)
            }
            (Kind::Login(_), _) if self.is_away() => Decision::Away,
            (Kind::Login(host), user) => match self.login_purpose(conn, user, host) {
                Some(purpose) => self.ask(conn, None, &format!("{place} {purpose}"), time),
                None => Decision::Refused,
            },
            _ => Decision::Refused,
        }
    }

    fn login_purpose(&self, conn: &UnixStream, user: &[u8], host: Option<&[u8]>) -> Option<String> {
        let Some(host) = host else {
            return (user == b"git").then(|| {
                "to log in as user git on an unknown host; this login does not name the host."
                    .to_string()
            });
        };
        let names: Vec<String> = self
            .hosts
            .iter()
            .filter(|(key, _)| key == host)
            .map(|(_, name)| clean(name.as_bytes()))
            .collect();

        if names.is_empty() {
            return None;
        }

        let host = format!("{} (host key {})", names.join(", "), fingerprint(host));

        if user == b"git" {
            return Some(format!("to log in as user git on {host}."));
        }

        // Shown as sent: a cleaned `ro<ot` would read as `root`.
        let user = login_name(user)?;

        peer::is_ssh(conn, &self.proc, &self.unit)
            .then(|| format!("for a shell as user {user}, not a git login, on {host}."))
    }

    fn ask(
        &self,
        conn: &UnixStream,
        window_key: Option<&[u8]>,
        text: &str,
        time: Duration,
    ) -> Decision {
        let options: &[&str] = if window_key.is_some() {
            &[WINDOW_BUTTON, NO_WRAP]
        } else {
            &[NO_WRAP]
        };
        let text = peer::text(text, conn, &self.proc, &self.unit);
        let answer = self
            .prompt
            .ask_until(Instant::now() + time, options, &text, &|| !gone(conn));

        match (answer, window_key) {
            (Answer::Allowed, _) => Decision::Allowed,
            (Answer::Extra, Some(key)) => {
                *self.window.lock().expect("no thread panics holding it") =
                    Some((boottime() + WINDOW_LENGTH, key.to_vec()));
                Decision::WindowOpened
            }
            (Answer::Extra, None) | (Answer::Denied, _) => Decision::Denied,
            (Answer::Refused, _) => Decision::Refused,
            (Answer::NoTerminal, _) => Decision::NoTerminal,
        }
    }

    fn window_open(&self, now: Duration, key: &[u8]) -> bool {
        self.window
            .lock()
            .expect("no thread panics holding it")
            .as_ref()
            .is_some_and(|(until, approved)| now < *until && approved == key)
    }
}

impl Server for Filter {
    fn handle(&'static self, conn: UnixStream) {
        // Buffered, so closing after a refusal does not reset the client before it reads the reply.
        let mut reader = BufReader::new(&conn);
        let mut waited = None;

        loop {
            let mut head = [0; 4];

            if reader.read_exact(&mut head).is_err() {
                return;
            }

            let length = u32::from_be_bytes(head);

            if length == 0 || length as usize > MAX_MESSAGE {
                self.refuse(&conn, "length", &length.to_string());
                return;
            }

            let mut body = vec![0; length as usize];

            if reader.read_exact(&mut body).is_err() {
                self.note("truncated", "-", "-", Decision::Refused);
                return;
            }

            // A remote host asks through the jail's own ssh, which hides that it is not the jail.
            if announces_forwarding(&body) {
                self.refuse(&conn, "forwarded", "-");
                return;
            }

            let reply = if body == [REQUEST_IDENTITIES] {
                self.note("identities", "-", "-", Decision::Allowed);

                let (reply, deadline) = self.identities(&conn, &body);

                waited = deadline.or(waited);
                reply
            } else {
                self.answer(&conn, &body, waited)
            };

            if (&conn).write_all(&reply).is_err() {
                return;
            }
        }
    }

    fn overloaded(&self, _conn: UnixStream) {
        self.note("connections", "-", "-", Decision::Refused);
    }

    fn spawn_failed(&self, e: &io::Error) {
        // A closed stderr must not take the filter down with it.
        let _ = writeln!(io::stderr(), "ssh-filter: thread: {e}");
    }
}

pub(crate) fn known_hosts(text: &str) -> Vec<(Vec<u8>, String)> {
    let mut hosts = Vec::new();

    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(names), Some(_), Some(blob)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };

        if names.starts_with(['#', '@', '|']) {
            continue;
        }

        if let Ok(key) = STANDARD.decode(blob) {
            hosts.extend(names.split(',').map(|name| (key.clone(), name.to_owned())));
        }
    }

    hosts
}

pub(crate) fn clean(value: &[u8]) -> String {
    value
        .iter()
        .filter(|&&b| (b' '..=b'~').contains(&b) && !b"<>&".contains(&b))
        .map(|&b| if b == b' ' { '_' } else { char::from(b) })
        .take(64)
        .collect()
}

// Cleaned, a refused `ro<ot` would read as `root`.
fn escaped(user: &[u8]) -> String {
    user.iter()
        .take(64)
        .map(|&b| {
            if b.is_ascii_alphanumeric() || b"_.-".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("\\x{b:02x}")
            }
        })
        .collect()
}

fn fingerprint(key: &[u8]) -> String {
    format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(key)))
}

pub(crate) fn forward(upstream: &Path, body: &[u8]) -> Vec<u8> {
    upstream_reply(upstream, body).unwrap_or_else(|_| FAILURE.to_vec())
}

fn upstream_reply(upstream: &Path, body: &[u8]) -> io::Result<Vec<u8>> {
    let mut conn = UnixStream::connect(upstream)?;
    let len = u32::try_from(body.len()).map_err(|_| io::Error::other("body too long"))?;

    conn.write_all(&[&len.to_be_bytes()[..], body].concat())?;

    let mut head = [0; 4];

    conn.read_exact(&mut head)?;

    let length = u32::from_be_bytes(head) as usize;

    if length == 0 || length > MAX_MESSAGE {
        return Err(io::Error::other("bad reply length"));
    }

    let mut reply = head.to_vec();

    reply.resize(4 + length, 0);
    conn.read_exact(&mut reply[4..])?;

    Ok(reply)
}

#[cfg(test)]
mod tests {
    use crate::peer::tests::{INSIDE, Proc, UNIT};

    use super::*;

    const HOST: &[u8] = b"listed";
    const TIME: Duration = Duration::from_secs(1);
    const OUTSIDE: &str = "0::/user.slice/user-1000.slice/docker.service\n";

    // No program can show its prompts, so a request it would ask about is denied.
    fn filter(proc: &Proc) -> Filter {
        Filter {
            auto: false,
            window: Mutex::new(None),
            upstream: PathBuf::new(),
            unit: UNIT.to_string(),
            git_root: "/repo".to_string(),
            proc: proc.0.clone(),
            prompt: Prompt::new(PathBuf::new(), 1),
            hosts: vec![(HOST.to_vec(), "git.example.com".to_string())],
            unlock: None,
            unlock_timeout: Duration::ZERO,
            screen: None,
            unlocking: Mutex::default(),
            grants: None,
        }
    }

    // A proc filesystem where the test process, the peer of its own socket pairs, runs `cmdline`.
    fn peer(cgroup: &str, cmdline: &[u8]) -> (Proc, UnixStream) {
        let proc = Proc::new();
        let (conn, _) = UnixStream::pair().unwrap();

        proc.add(std::process::id() as i32, 0, cgroup, cmdline, b"");

        (proc, conn)
    }

    #[test]
    fn login_is_asked_or_refused_by_user_and_host() {
        let (proc, conn) = peer(INSIDE, b"ssh\0root@git.example.com\0");
        let filter = filter(&proc);
        let host = format!("git.example.com (host key {})", fingerprint(HOST));

        assert_eq!(
            filter.login_purpose(&conn, b"git", Some(HOST)).unwrap(),
            format!("to log in as user git on {host}.")
        );
        assert_eq!(
            filter.login_purpose(&conn, b"root", Some(HOST)).unwrap(),
            format!("for a shell as user root, not a git login, on {host}.")
        );
        assert_eq!(
            filter.login_purpose(&conn, b"git", None).unwrap(),
            "to log in as user git on an unknown host; this login does not name the host."
        );

        for (user, host) in [
            (&b"ro<ot"[..], Some(HOST)),
            (b"git", Some(b"unlisted")),
            (b"root", Some(b"unlisted")),
            (b"ro<ot", Some(b"unlisted")),
            (b"root", None),
            (b"ro<ot", None),
        ] {
            assert_eq!(filter.login_purpose(&conn, user, host), None, "{user:?}");
        }
    }

    #[test]
    fn login_as_another_user_needs_ssh_in_the_unit_as_peer() {
        for (cgroup, cmdline, asked) in [
            (INSIDE, &b"ssh\0host\0"[..], true),
            (INSIDE, b"/nix/store/x-openssh/bin/ssh\0-W\0", true),
            (INSIDE, b"docker\0build\0--ssh\0default\0", false),
            (
                INSIDE,
                b"/libexec/docker/cli-plugins/docker-buildx\0ssh\0",
                false,
            ),
            (INSIDE, b"ssh-add\0-l\0", false),
            (INSIDE, b"ssh/x\0", false),
            (INSIDE, b"ssh host\0", false),
            (INSIDE, b"", false),
            (OUTSIDE, b"ssh\0host\0", false),
        ] {
            let (proc, conn) = peer(cgroup, cmdline);
            let filter = filter(&proc);
            let command = String::from_utf8_lossy(cmdline);

            assert_eq!(
                filter.login_purpose(&conn, b"root", Some(HOST)).is_some(),
                asked,
                "{command:?} in {cgroup}"
            );
            assert!(filter.login_purpose(&conn, b"git", Some(HOST)).is_some());
        }

        let filter = filter(&Proc::new());
        let (conn, _) = UnixStream::pair().unwrap();

        assert_eq!(filter.login_purpose(&conn, b"root", Some(HOST)), None);
    }

    #[test]
    fn auto_mode_and_an_open_window_still_ask_for_a_login() {
        let (proc, conn) = peer(INSIDE, b"ssh\0");

        proc.name(std::process::id() as i32, "ssh-keygen");
        let window = Some((boottime() + WINDOW_LENGTH, b"key".to_vec()));
        let decide = |filter: &Filter, kind, detail| {
            filter.decide(&conn, b"key", kind, detail, TIME).as_str()
        };

        for (auto, window, signature) in [(true, None, "auto"), (false, window, "window")] {
            let filter = Filter {
                auto,
                window: Mutex::new(window),
                ..filter(&proc)
            };

            assert_eq!(decide(&filter, Kind::Sshsig, b"git"), signature);

            for user in [&b"root"[..], b"git"] {
                assert_eq!(decide(&filter, Kind::Login(Some(HOST)), user), "denied");
            }

            assert_eq!(decide(&filter, Kind::Login(None), b"git"), "denied");
            assert_eq!(decide(&filter, Kind::Login(None), b"root"), "refused");
        }
    }

    #[test]
    fn a_git_signature_is_refused_to_ssh_itself_in_every_mode() {
        let window = || Some((boottime() + WINDOW_LENGTH, b"key".to_vec()));

        for (name, cmdline, refused) in [
            ("ssh", &b"ssh\0-R\0r.sock:/run/agent\0host\0"[..], true),
            ("ssh", b"ssh: /home/user/.ssh/ctl [mux]\0", true),
            ("ssh-keygen", b"ssh-keygen\0-Y\0sign\0", false),
            ("git", b"git\0commit\0", false),
        ] {
            let (proc, conn) = peer(INSIDE, cmdline);

            proc.name(std::process::id() as i32, name);

            for (auto, window, signature) in [
                (true, None, "auto"),
                (false, window(), "window"),
                // The prompt of these tests cannot start, which counts as a denial.
                (false, None, "denied"),
            ] {
                let filter = Filter {
                    auto,
                    window: Mutex::new(window),
                    ..filter(&proc)
                };

                assert_eq!(
                    filter
                        .decide(&conn, b"key", Kind::Sshsig, b"git", TIME)
                        .as_str(),
                    if refused { "refused" } else { signature },
                    "{name}: {}",
                    String::from_utf8_lossy(cmdline)
                );
            }
        }
    }

    #[test]
    fn a_git_signature_is_refused_to_a_peer_that_cannot_be_read() {
        let proc = Proc::new();
        let (conn, _) = UnixStream::pair().unwrap();

        for auto in [true, false] {
            let filter = Filter {
                auto,
                ..filter(&proc)
            };

            assert_eq!(
                filter
                    .decide(&conn, b"key", Kind::Sshsig, b"git", TIME)
                    .as_str(),
                "refused"
            );
        }
    }

    #[test]
    fn worst_login_as_another_user_fits_an_80_by_24_prompt() {
        let proc = Proc::new();
        let pid = std::process::id() as i32;
        let command = [b"ssh\0".to_vec(), vec![b'w'; 200]].concat();

        for pid in pid..pid + 8 {
            proc.add(pid, pid + 1, INSIDE, &command, b"CLAUDE_SSH_REASON=why\0");
        }

        let names = [
            "git.example-company.com",
            "[git.example-company.com]:2222",
            "mirror.example-company.com",
        ];
        let user = "u".repeat(32);
        let (conn, _) = UnixStream::pair().unwrap();

        for root in ["/".repeat(4096), "/".repeat(peer::ROW)] {
            let filter = Filter {
                git_root: peer::cut(&root, peer::ROW, false),
                hosts: names.map(|name| (HOST.to_vec(), name.to_string())).into(),
                ..filter(&proc)
            };
            let purpose = filter
                .login_purpose(&conn, user.as_bytes(), Some(HOST))
                .unwrap();
            let sentence = format!(
                "Claude jail claude-jail-4194304 in {} asks to use SSH key {} {purpose}",
                filter.git_root,
                fingerprint(HOST)
            );
            let text = peer::text(&sentence, &conn, &proc.0, UNIT);

            assert!(text.lines().all(|line| line.len() <= peer::ROW), "{text}");
            assert!(
                text.replace('\n', " ")
                    .contains(&format!("for a shell as user {user}, not a git login, on")),
                "{text}"
            );
            // An origin title and a blank, the text, a blank, two choices and the key hint, then
            // the countdown and the wait line, inside the border's 22 rows.
            assert!(2 + text.lines().count() + 1 + 2 + 1 + 2 <= 22, "{text}");
        }
    }

    #[test]
    fn window_covers_only_the_approved_key_until_its_deadline() {
        let until = boottime() + WINDOW_LENGTH;
        let filter = Filter {
            window: Mutex::new(Some((until, b"a".to_vec()))),
            ..filter(&Proc::new())
        };
        let before = until - Duration::from_secs(1);

        assert!(filter.window_open(before, b"a"));
        assert!(!filter.window_open(before, b"b"));
        assert!(!filter.window_open(until, b"a"));
    }
}
