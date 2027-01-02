//! Git-over-SSH relay for reads and for pushes approved in advance. Request: u32 BE length,
//! NUL-ended `GIT_PROTOCOL` and arguments, fds 0-2 as `SCM_RIGHTS`. Reply: [`DECLINED`], or
//! [`EXIT`], the exit status as i32 BE and up to the end of the stream a message for stderr.
//! With [`PUSH_GRANT`] as the first argument the others are a request about those approvals.

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::str::FromStr;
use std::sync::Mutex;
use std::time::Duration;
use std::{io, mem, str, thread};

use host_service::{DECLINED, EXIT, PUSH_GRANT, Server, close_inherited};
use nix::errno::Errno;
use nix::libc;
use nix::sys::prctl::set_pdeathsig;
use nix::sys::signal::Signal;
use nix::sys::socket::{MsgFlags, recv};
use nix::unistd::{getpid, getppid};

use crate::filter::{Decision, Filter, REQUEST_IDENTITIES, clean};
use crate::grant::Mode;

const MAX_REQUEST: usize = 16 << 10;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
pub(crate) const NOT_APPROVED: &str = "away: not approved; /back ends this";
const CHILD_POLL: Duration = Duration::from_millis(50);
const SSH_OPTIONS: [&str; 19] = [
    "-T",
    "-a",
    "-x",
    "-o",
    "BatchMode=yes",
    "-o",
    "IdentityFile=none",
    "-o",
    "ControlPath=none",
    "-o",
    "EscapeChar=none",
    "-o",
    "ProxyCommand=none",
    "-o",
    "ClearAllForwardings=yes",
    "-o",
    "ConnectTimeout=30",
    "-o",
    "ServerAliveInterval=30",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Service {
    Read,
    Push,
}

/// What the relay runs as `git@<host>`: `git-upload-pack` or `git-receive-pack` on `path`.
pub(crate) struct Remote<'a> {
    service: Service,
    host: &'a str,
    port: Option<u16>,
    /// The host as the known hosts name it, with a port other than 22.
    pub(crate) known: String,
    pub(crate) path: &'a str,
    send_env: bool,
}

impl Remote<'_> {
    pub(crate) fn address(&self) -> String {
        format!(
            "{}:{}",
            clean(self.host.as_bytes()),
            self.port.unwrap_or(22)
        )
    }
}

/// The read or push in git's ssh arguments `args` with `GIT_PROTOCOL` value `protocol`, or `None`
/// when it is anything but a plain protocol 2 `git-upload-pack` or a `git-receive-pack`, as `git` of
/// a host listed in `hosts`.
fn parse<'a>(
    mut args: &[&'a str],
    protocol: &str,
    hosts: &[(Vec<u8>, String)],
) -> Option<Remote<'a>> {
    let send_env = if let ["-o", "SendEnv=GIT_PROTOCOL", rest @ ..] = args {
        args = rest;
        true
    } else {
        false
    };

    if let ["-4" | "-6", rest @ ..] = args {
        args = rest;
    }

    let port = if let ["-p", port, rest @ ..] = args {
        args = rest;
        Some(number(port).filter(|&port| port != 0)?)
    } else {
        None
    };
    let [destination, command] = args else {
        return None;
    };
    let host = destination.strip_prefix("git@")?;
    let (program, path) = command.strip_suffix('\'')?.split_once(" '")?;
    let service = match program {
        "git-upload-pack" if protocol == "version=2" => Service::Read,
        "git-receive-pack" => Service::Push,
        _ => return None,
    };
    let known = match port {
        None | Some(22) => host.to_owned(),
        Some(port) => format!("[{host}]:{port}"),
    };

    let host_ok = host
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');

    (host_ok && is_path(path) && hosts.iter().any(|(_, name)| *name == known)).then_some(Remote {
        service,
        host,
        port,
        known,
        path,
        send_env: send_env && service == Service::Read,
    })
}

/// Whether the relay passes `path` on to ssh as the path of a repository.
pub(crate) fn is_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('-')
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._~/-".contains(&b))
}

/// The number `text` holds in ASCII digits, without a sign.
pub(crate) fn number<N: FromStr>(text: &str) -> Option<N> {
    text.parse()
        .ok()
        .filter(|_| text.bytes().all(|b| b.is_ascii_digit()))
}

/// The relay listener of a filter: runs the ssh binary `ssh` with the jail ssh config `config`.
pub(crate) struct Relay {
    pub(crate) filter: &'static Filter,
    pub(crate) ssh: PathBuf,
    pub(crate) config: PathBuf,
    /// Whether the session may ask for pushes to be approved.
    pub(crate) owner: bool,
    /// How often the session revoked, held locked while a grant is written or removed.
    pub(crate) revokes: Mutex<u64>,
}

impl Relay {
    fn command(&self, remote: &Remote, stdio: [Stdio; 3]) -> Command {
        let mut command = Command::new(&self.ssh);
        let [stdin, stdout, stderr] = stdio;
        let program = match remote.service {
            Service::Read => "git-upload-pack",
            Service::Push => "git-receive-pack",
        };

        command.arg("-F").arg(&self.config).args(SSH_OPTIONS);

        if remote.send_env {
            command.args(["-o", "SendEnv=GIT_PROTOCOL"]);
        }

        if let Some(port) = remote.port {
            command.arg("-p").arg(port.to_string());
        }

        command
            .arg("--")
            .arg(format!("git@{}", remote.host))
            .arg(format!("{program} '{}'", remote.path))
            .env_clear()
            .env("SSH_AUTH_SOCK", &self.filter.upstream)
            .stdin(stdin)
            .stdout(stdout)
            .stderr(stderr);

        if remote.send_env {
            command.env("GIT_PROTOCOL", "version=2");
        }

        let parent = getpid();

        // The handling thread reaps the child before it ends, so the death signal fires only
        // when the filter exits; the parent check covers an exit before prctl ran.
        // SAFETY: the closure runs between fork and exec and only calls prctl, getppid and
        // close_range.
        unsafe {
            command.pre_exec(move || {
                set_pdeathsig(Signal::SIGKILL)?;

                if getppid() != parent {
                    return Err(io::Error::other("the filter exited"));
                }

                close_inherited();
                Ok(())
            });
        }

        command
    }

    /// Fails with the status for the client when ssh cannot be started.
    pub(crate) fn start(&self, remote: &Remote, stdio: [Stdio; 3]) -> Result<Child, i32> {
        let spawned = self.command(remote, stdio).spawn();
        let decision = if spawned.is_ok() {
            Decision::Allowed
        } else {
            Decision::SpawnFailed
        };

        // Which push it is, and whether it is approved, shows only once ssh runs.
        let kind = match remote.service {
            Service::Read => "relay",
            Service::Push => "push-login",
        };

        self.filter.note(
            kind,
            &remote.address(),
            &clean(remote.path.as_bytes()),
            decision,
        );

        spawned.map_err(|_| 255)
    }

    // `None` once the client has left.
    fn read(&'static self, conn: &UnixStream, remote: &Remote, stdio: [Stdio; 3]) -> Option<i32> {
        self.filter.identities(conn, &[REQUEST_IDENTITIES]);

        if left(conn) {
            return None;
        }

        match self.start(remote, stdio) {
            Ok(child) => wait(conn, child, || Ok(())).ok(),
            Err(status) => Some(status),
        }
    }

    fn refuse(&self, conn: &UnixStream, args: &[&str]) {
        let field = |back: usize| {
            args.len()
                .checked_sub(back)
                .map_or_else(|| "-".to_owned(), |i| clean(args[i].as_bytes()))
        };
        let destination = match args.windows(2).find(|pair| pair[0] == "-p") {
            Some(pair) => format!("{}:{}", field(2), clean(pair[1].as_bytes())),
            None => field(2),
        };

        self.turn_away(conn, &destination, &field(1));
    }

    // A declined client runs its own ssh, whose login prompts. While the user is away none does.
    fn turn_away(&self, mut conn: &UnixStream, detail: &str, command: &str) {
        if self.filter.is_away() {
            self.filter.note("relay", detail, command, Decision::Away);
            answer(conn, 1, NOT_APPROVED);
        } else {
            self.filter
                .note("relay", detail, command, Decision::Refused);
            // A client that already left needs no answer.
            let _ = conn.write_all(&[DECLINED]);
        }
    }
}

impl Server for Relay {
    fn handle(&'static self, conn: UnixStream) {
        // A silent client would hold a slot for good; the later checks peek without blocking.
        let Some((body, fds)) = conn
            .set_read_timeout(Some(REQUEST_TIMEOUT))
            .ok()
            .and_then(|()| receive(&conn))
        else {
            self.refuse(&conn, &[]);
            return;
        };
        let fields: Option<Vec<&str>> = body.strip_suffix(b"\0").and_then(|body| {
            body.split(|&b| b == 0)
                .map(|field| str::from_utf8(field).ok())
                .collect()
        });
        let Some(fields) = fields else {
            self.refuse(&conn, &[]);
            return;
        };
        let (protocol, args) = fields
            .split_first()
            .expect("split yields one field at least");

        if let [PUSH_GRANT, request @ ..] = args {
            let (status, said) = self.control(&conn, request);

            answer(&conn, status, &said);
            return;
        }

        let (Ok(stdio), Some(remote)) = (
            <[OwnedFd; 3]>::try_from(fds),
            parse(args, protocol, &self.filter.hosts),
        ) else {
            self.refuse(&conn, args);
            return;
        };
        let answered = match remote.service {
            Service::Read => self
                .read(&conn, &remote, stdio.map(Stdio::from))
                .map(|status| (status, String::new())),
            Service::Push => {
                let grant = self.filter.grants.as_ref().and_then(|grants| {
                    let mode = grants.mode()?;

                    (mode == Mode::Away || grants.has_push(&remote.known, remote.path))
                        .then_some((grants, mode))
                });
                let Some((grants, mode)) = grant else {
                    self.refuse(&conn, args);
                    return;
                };

                self.push(&conn, &remote, grants, mode, stdio)
            }
        };

        if let Some((status, said)) = answered {
            answer(&conn, status, &said);
        }
    }

    fn overloaded(&self, conn: UnixStream) {
        self.turn_away(&conn, "connections", "-");
    }

    fn spawn_failed(&self, e: &io::Error) {
        self.filter.spawn_failed(e);
    }
}

fn answer(mut conn: &UnixStream, status: i32, said: &str) {
    // A client that already left needs no answer.
    let _ = conn.write_all(&[&[EXIT][..], &status.to_be_bytes(), said.as_bytes()].concat());
}

/// Whether the client of `conn` has left. It never sends anything after its request, and a peek
/// alone would take unread data for a client still there.
pub(crate) fn left(conn: &UnixStream) -> bool {
    let peeked = recv(
        conn.as_raw_fd(),
        &mut [0; 1],
        MsgFlags::MSG_PEEK | MsgFlags::MSG_DONTWAIT,
    );

    !matches!(peeked, Err(Errno::EAGAIN))
}

/// The exit status of `child` once it ends.
///
/// # Errors
///
/// Fails after killing `child`: with [`ConnectionAborted`] because the client of `conn` has left, or
/// with the error of `check`.
///
/// [`ConnectionAborted`]: io::ErrorKind::ConnectionAborted
pub(crate) fn wait(
    conn: &UnixStream,
    mut child: Child,
    check: impl Fn() -> io::Result<()>,
) -> io::Result<i32> {
    loop {
        let goes_on = match child.try_wait() {
            Ok(Some(status)) => {
                return Ok(status
                    .code()
                    .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)));
            }
            Ok(None) if left(conn) => Err(io::ErrorKind::ConnectionAborted.into()),
            Ok(None) => check(),
            Err(e) => Err(e),
        };

        if let Err(e) = goes_on {
            end(child);
            return Err(e);
        }

        thread::sleep(CHILD_POLL);
    }
}

/// Kills `child` and reaps it.
pub(crate) fn end(mut child: Child) {
    // A child that exited meanwhile fails the kill, and wait() then only reaps it.
    let _ = child.kill();
    let _ = child.wait();
}

fn receive(mut conn: &UnixStream) -> Option<(Vec<u8>, Vec<OwnedFd>)> {
    let mut head = [0_u8; 4];
    // Room for SCM_MAX_FD, so extra descriptors arrive here and get closed.
    let mut space = [0_u64; 129];
    let mut iov = libc::iovec {
        iov_base: head.as_mut_ptr().cast(),
        iov_len: head.len(),
    };
    // SAFETY: an all-zero msghdr is a valid empty one.
    let mut msg: libc::msghdr = unsafe { mem::zeroed() };

    msg.msg_iov = &raw mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = space.as_mut_ptr().cast();
    msg.msg_controllen = mem::size_of_val(&space);

    // SAFETY: msg points at live buffers of the lengths it states.
    let received = unsafe { libc::recvmsg(conn.as_raw_fd(), &raw mut msg, libc::MSG_CMSG_CLOEXEC) };
    let mut fds = Vec::new();

    // Walked even when truncated: the kernel also truncates when it runs out of descriptor
    // slots partway, and the descriptors it installed until then must still be closed.
    // SAFETY: the kernel wrote well-formed headers up to msg_controllen, and every SCM_RIGHTS
    // descriptor is new to this process and owned by nothing else.
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&raw const msg);

        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let data = libc::CMSG_DATA(cmsg).cast::<RawFd>();
                let count =
                    ((*cmsg).cmsg_len - libc::CMSG_LEN(0) as usize) / mem::size_of::<RawFd>();

                fds.extend((0..count).map(|i| OwnedFd::from_raw_fd(data.add(i).read_unaligned())));
            }

            cmsg = libc::CMSG_NXTHDR(&raw const msg, cmsg);
        }
    }

    let received = usize::try_from(received).ok().filter(|&n| n > 0)?;

    fds.truncate(3);
    conn.read_exact(&mut head[received..]).ok()?;

    let length = u32::from_be_bytes(head) as usize;

    if length > MAX_REQUEST {
        return None;
    }

    let mut body = vec![0; length];

    conn.read_exact(&mut body).ok()?;

    // Declined only after the read, since closing on unread data resets the client before it
    // reads the answer.
    (msg.msg_flags & libc::MSG_CTRUNC == 0).then_some((body, fds))
}

#[cfg(test)]
mod tests {
    use super::*;

    const V2: &str = "version=2";
    const HOSTS: [&str; 3] = [
        "git.example.com",
        "[git.example.com]:222",
        "other.example.org",
    ];

    fn read(args: &[&str], protocol: &str) -> Option<String> {
        let hosts: Vec<_> = HOSTS
            .iter()
            .map(|name| (Vec::new(), (*name).to_owned()))
            .collect();

        parse(args, protocol, &hosts)
            .filter(|r| r.service == Service::Read)
            .map(|r| format!("{}:{:?}:{}:{}", r.host, r.port, r.path, r.send_env))
    }

    #[test]
    fn accepts_plain_upload_pack_of_known_hosts() {
        for (args, fetch) in [
            (
                &["git@git.example.com", "git-upload-pack 'owner/r.git'"][..],
                "git.example.com:None:owner/r.git:false",
            ),
            (
                &["git@git.example.com", "git-upload-pack '/owner/r.git'"],
                "git.example.com:None:/owner/r.git:false",
            ),
            (
                &[
                    "-o",
                    "SendEnv=GIT_PROTOCOL",
                    "git@git.example.com",
                    "git-upload-pack '~u/r.git'",
                ],
                "git.example.com:None:~u/r.git:true",
            ),
            (
                &[
                    "-o",
                    "SendEnv=GIT_PROTOCOL",
                    "-6",
                    "-p",
                    "222",
                    "git@git.example.com",
                    "git-upload-pack '/r.git'",
                ],
                "git.example.com:Some(222):/r.git:true",
            ),
            (
                &[
                    "-4",
                    "-p",
                    "22",
                    "git@git.example.com",
                    "git-upload-pack 'r'",
                ],
                "git.example.com:Some(22):r:false",
            ),
            (
                &["git@other.example.org", "git-upload-pack 'a-b_c.d/e'"],
                "other.example.org:None:a-b_c.d/e:false",
            ),
        ] {
            assert_eq!(read(args, V2).as_deref(), Some(fetch), "{args:?}");
        }
    }

    #[test]
    fn declines_everything_else() {
        let ok = "git-upload-pack 'r.git'";

        for (args, protocol) in [
            (&["git@git.example.com", "git-receive-pack 'r.git'"][..], V2),
            (&["git@git.example.com", "git-upload-archive 'r.git'"], V2),
            (&["other@git.example.com", ok], V2),
            (&["git.example.com", ok], V2),
            (&["@git.example.com", ok], V2),
            (&["git@-oProxyCommand=x", ok], V2),
            (&["git@.example.com", ok], V2),
            (&["git@", ok], V2),
            (&["git@git.example.com:22", ok], V2),
            (&["git@git.example.com", "git-upload-pack '-r.git'"], V2),
            (&["git@git.example.com", "git-upload-pack 'r'\\''.git'"], V2),
            (&["git@git.example.com", "git-upload-pack \"r.git\""], V2),
            (&["git@git.example.com", "git-upload-pack 'r .git'"], V2),
            (&["git@git.example.com", "git-upload-pack ''"], V2),
            (&["git@git.example.com", "git-upload-pack 'r.git' x"], V2),
            (&["git@git.example.com", "git-upload-pack  'r.git'"], V2),
            (&["git@git.example.com", "git-upload-pack r.git"], V2),
            (&["-o", "ProxyCommand=x", "git@git.example.com", ok], V2),
            (&["-G", "git@git.example.com", ok], V2),
            (&["-oSendEnv=GIT_PROTOCOL", "git@git.example.com", ok], V2),
            (
                &["-o", "SendEnv GIT_PROTOCOL", "git@git.example.com", ok],
                V2,
            ),
            (&["-o", "SendEnv=*", "git@git.example.com", ok], V2),
            (&["-p", "22", "-6", "git@git.example.com", ok], V2),
            (
                &[
                    "-6",
                    "-o",
                    "SendEnv=GIT_PROTOCOL",
                    "git@git.example.com",
                    ok,
                ],
                V2,
            ),
            (&["-4", "-6", "git@git.example.com", ok], V2),
            (&["git@unlisted.example.com", ok], V2),
            (&["-p", "222", "git@other.example.org", ok], V2),
            (&["-p", "2222", "git@git.example.com", ok], V2),
            (&["-p", "0", "git@git.example.com", ok], V2),
            (&["-p", "65536", "git@git.example.com", ok], V2),
            (&["-p", "+22", "git@git.example.com", ok], V2),
            (&["-p", "2a", "git@git.example.com", ok], V2),
            (&["-p", "", "git@git.example.com", ok], V2),
            (&["-p222", "git@git.example.com", ok], V2),
            (&["git@git.example.com", ok], ""),
            (
                &["-o", "SendEnv=GIT_PROTOCOL", "git@git.example.com", ok],
                "",
            ),
            (&["git@git.example.com", ok], "version=1"),
            (
                &["-o", "SendEnv=GIT_PROTOCOL", "git@git.example.com", ok],
                "version=1",
            ),
            (&["git@git.example.com", ok], "version=2:x"),
            (&["git@git.example.com"], V2),
            (&["git@git.example.com", ok, "x"], V2),
            (&[], V2),
        ] {
            assert_eq!(read(args, protocol), None, "{args:?} {protocol}");
        }
    }

    #[test]
    fn accepts_a_push_with_any_protocol_and_passes_none_on() {
        let hosts = [(Vec::new(), "[git.example.com]:222".to_owned())];
        let args = [
            "-o",
            "SendEnv=GIT_PROTOCOL",
            "-p",
            "222",
            "git@git.example.com",
            "git-receive-pack '/r.git'",
        ];

        for protocol in ["", "version=1", V2] {
            let remote = parse(&args, protocol, &hosts).unwrap();

            assert_eq!(remote.service, Service::Push);
            assert_eq!(
                (&*remote.known, remote.path),
                ("[git.example.com]:222", "/r.git")
            );
            assert!(!remote.send_env);
        }

        for command in ["git-receive-pack '-r'", "git-receive-pack 'r' 'x'"] {
            assert!(parse(&["-p", "222", "git@git.example.com", command], "", &hosts).is_none());
        }
    }

    #[test]
    fn unlisted_port_of_a_host_listed_on_another_is_declined() {
        let hosts = [(Vec::new(), "[git.example.com]:222".to_owned())];
        let ok = "git-upload-pack 'r.git'";

        assert!(parse(&["git@git.example.com", ok], V2, &hosts).is_none());
        assert!(parse(&["-p", "22", "git@git.example.com", ok], V2, &hosts).is_none());
    }
}
