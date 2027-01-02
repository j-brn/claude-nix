use std::io::{self, IoSlice, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{fs, thread};

use host_service::boottime;
use nix::sys::socket::{ControlMessage, MsgFlags, sendmsg};
use nix::unistd::Pid;
use test_support::{
    Log, Served, WAIT, Zenity, bash, install_executable, listening, short_socket_dir, unique,
    wait_until,
};

pub(crate) const UNIT: &str = "claude-jail-test";
pub(crate) const SSH_FILTER: &str = env!("CARGO_BIN_EXE_ssh-filter");
const CLIENT: &str = env!("CARGO_BIN_EXE_claude-git-ssh");
const HOST_BLOB: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB";
pub(crate) const READ: &str = "git-upload-pack '/owner/r.git'";
pub(crate) const V2: &str = "version=2";
const HOST_OPTIONS: [&str; 19] = [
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

pub(crate) const GRANT: &str = "grants/task-1230-0547";

// Builtins only, since the relay runs it with an empty environment and so without PATH.
const STUB_SSH: &str = r#"#!@bash@
printf '%s\0' "$@" > '@base@/args'
while IFS= read -r -d '' var; do printf '%s\0' "$var"; done < /proc/$$/environ > '@base@/env'
echo $$ > '@base@/pid'
IFS= read -r line
printf 'out:%s\n' "$line"
printf 'err:%s\n' "$line" >&2
if [[ -e '@base@/signal' ]]; then kill -TERM $$; fi
exit "$(< '@base@/status')"
"#;

const FALLBACK_SSH: &str = r#"#!@bash@
printf '%s\0' "$@" > '@base@/fallback-args'
exit 7
"#;

pub(crate) struct Relay {
    pub(crate) base: PathBuf,
    pub(crate) sock: PathBuf,
    pub(crate) relay: PathBuf,
    pub(crate) upstream: PathBuf,
    pub(crate) log: Log,
    pub(crate) server: Served,
    pub(crate) keys: Arc<AtomicU32>,
    pub(crate) zenity: Zenity,
}

impl Relay {
    pub(crate) fn start() -> Self {
        Self::spawn(true, false, |_, _| {})
    }

    pub(crate) fn spawn(
        relay: bool,
        unlock: bool,
        setup: impl FnOnce(&mut Command, &Path),
    ) -> Self {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(unique("ssh-relay"));

        fs::create_dir_all(base.join("path")).unwrap();

        let sockets = short_socket_dir(&base);
        let sock = sockets.join("filter.sock");
        let relay_sock = sockets.join("relay.sock");
        let upstream = sockets.join("upstream.sock");
        let hosts = base.join("known_hosts");
        let zenity = Zenity::install(&base);
        let keys = Arc::new(AtomicU32::new(1));
        let script = |text: &str| {
            text.replace("@bash@", &bash().to_string_lossy())
                .replace("@base@", &base.to_string_lossy())
        };

        fs::write(
            &hosts,
            format!("git.example.com,[git.example.com]:222 ssh-ed25519 {HOST_BLOB}\n"),
        )
        .unwrap();
        fs::write(base.join("status"), "3").unwrap();
        install_executable(&base.join("ssh"), &script(STUB_SSH));
        install_executable(&base.join("path/ssh"), &script(FALLBACK_SSH));
        serve_upstream(UnixListener::bind(&upstream).unwrap(), Arc::clone(&keys));

        let mut command = Command::new(SSH_FILTER);

        if relay {
            command
                .arg("--relay")
                .arg(&relay_sock)
                .arg("--ssh")
                .arg(base.join("ssh"))
                .arg("--ssh-config")
                .arg("/jail/ssh_config");
        }

        if unlock {
            let program = base.join("unlock");

            install_executable(
                &program,
                &script("#!@bash@\necho launched >> '@base@/launches'\n"),
            );
            command.arg("--unlock").arg(program);
        }

        command
            .arg("--zenity")
            .arg(zenity.path())
            .arg("--prompt-timeout")
            .arg("45")
            .arg("--known-hosts")
            .arg(&hosts)
            .arg("confirm")
            .arg(&sock)
            .arg(&upstream)
            .arg(UNIT)
            .arg("/repo")
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        setup(&mut command, &base);

        let mut server = command.spawn().unwrap();
        let log = Log::capture(&mut server);

        assert!(
            wait_until(
                || listening(&sock) && (!relay || listening(&relay_sock)),
                WAIT
            ),
            "the filter did not start"
        );

        Self {
            base: base.clone(),
            sock,
            relay: relay_sock,
            upstream,
            log,
            server: Served::new(server, [base, sockets]),
            keys,
            zenity,
        }
    }

    // A filter that knows the grant file, with `grant` in it at the start.
    pub(crate) fn with_grant(owner: bool, grant: &str) -> Self {
        Self::spawn(true, false, |command, base| {
            let file = base.join(GRANT);

            write_grant(&file, grant);
            command
                .arg("--push-grant")
                .arg(file)
                .args(owner.then_some("--push-grant-owner"))
                .env("DISPLAY", ":test");
        })
    }

    // Gives a filter with an owner, which starts without a grant, the grant `grant`.
    pub(crate) fn owner_with_grant(grant: &str) -> Self {
        let f = Self::with_grant(true, "");

        write_grant(&f.base.join(GRANT), grant);
        f
    }

    pub(crate) fn grant(&self) -> Option<String> {
        fs::read_to_string(self.base.join(GRANT)).ok()
    }

    pub(crate) fn control(&self, args: &[&str]) -> Output {
        self.client(&[&["--push-grant"], args].concat(), None)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    pub(crate) fn client(&self, args: &[&str], protocol: Option<&str>) -> Command {
        let mut command = Command::new(CLIENT);

        command
            .args(args)
            .env_clear()
            .env("CLAUDE_SSH_FETCH_SOCK", &self.relay)
            .env("PATH", self.base.join("path"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(protocol) = protocol {
            command.env("GIT_PROTOCOL", protocol);
        }

        command
    }

    pub(crate) fn run(&self, command: &mut Command) -> Output {
        let mut child = command.spawn().unwrap();

        // Ssh may exit without reading, which closes the pipe before this write.
        match child.stdin.take().unwrap().write_all(b"hello\n") {
            Err(e) if e.kind() != io::ErrorKind::BrokenPipe => panic!("writing to ssh: {e}"),
            _ => {}
        }

        child.wait_with_output().unwrap()
    }

    pub(crate) fn file(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.base.join(name))
            .unwrap_or_default()
            .split_terminator('\0')
            .map(String::from)
            .collect()
    }

    pub(crate) fn ssh_args(&self) -> Vec<String> {
        self.file("args")
    }

    // Waits for a pid that parses, since the stub creates the file before it writes it.
    pub(crate) fn ssh_pid(&self) -> Pid {
        let mut pid = None;

        assert!(wait_until(
            || {
                pid = fs::read_to_string(self.base.join("pid"))
                    .ok()
                    .and_then(|text| text.trim().parse().ok());
                pid.is_some()
            },
            10
        ));

        Pid::from_raw(pid.unwrap())
    }

    pub(crate) fn held(&self) -> (Child, Pid) {
        let child = self
            .client(&["git@git.example.com", READ], Some(V2))
            .spawn()
            .unwrap();

        (child, self.ssh_pid())
    }
}

fn serve_upstream(listener: UnixListener, keys: Arc<AtomicU32>) {
    thread::spawn(move || {
        for conn in listener.incoming() {
            let mut conn = conn.unwrap();
            let mut head = [0; 4];

            conn.read_exact(&mut head).unwrap();
            conn.read_exact(&mut vec![0; u32::from_be_bytes(head) as usize])
                .unwrap();

            let count = keys.load(Ordering::SeqCst);
            let mut reply = [&[12][..], &count.to_be_bytes()].concat();

            for fill in 0..count {
                reply.extend(string(
                    &[&string(b"ssh-ed25519")[..], &string(&[fill as u8; 32])].concat(),
                ));
                reply.extend(string(b"comment"));
            }

            conn.write_all(&string(&reply)).unwrap();
        }
    });
}

// The text of an away grant for the next ten minutes, with one entry.
pub(crate) fn granting(entry: &str) -> String {
    granting_in("away", entry)
}

pub(crate) fn granting_in(mode: &str, entries: &str) -> String {
    format!("{} {mode}\n{entries}\n", boottime().as_secs() + 600)
}

pub(crate) fn write_grant(file: &Path, grant: &str) {
    let dir = file.parent().unwrap();

    if !dir.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .unwrap();
    }

    fs::write(file, grant).unwrap();
}

pub(crate) fn string(value: &[u8]) -> Vec<u8> {
    [&(value.len() as u32).to_be_bytes()[..], value].concat()
}

pub(crate) fn host_argv(extra: &[&str], destination: &str, command: &str) -> Vec<String> {
    ["-F", "/jail/ssh_config"]
        .iter()
        .chain(&HOST_OPTIONS)
        .chain(extra)
        .chain(&["--", destination, command])
        .map(|arg| (*arg).to_owned())
        .collect()
}

// A relayed request as the client frames it, without its descriptors.
pub(crate) fn request() -> Vec<u8> {
    string(format!("{V2}\0git@git.example.com\0{READ}\0").as_bytes())
}

pub(crate) fn send(conn: &UnixStream, fds: &[RawFd]) {
    sendmsg::<()>(
        conn.as_raw_fd(),
        &[IoSlice::new(&request())],
        &[ControlMessage::ScmRights(fds)],
        MsgFlags::empty(),
        None,
    )
    .unwrap();
}

pub(crate) fn open_fds(pid: u32) -> usize {
    fs::read_dir(format!("/proc/{pid}/fd")).unwrap().count()
}

pub(crate) fn alive(pid: Pid) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}
