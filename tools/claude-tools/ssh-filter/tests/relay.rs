//! Black-box checks of the read relay for git over SSH: each test starts its own filter with a
//! stub ssh, a fake upstream agent and the real `claude-git-ssh` in a fresh directory.

use std::io::{self, IoSlice, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use std::{fs, thread};

use nix::libc;
use nix::sys::signal::{Signal, kill};
use nix::sys::socket::{ControlMessage, MsgFlags, sendmsg};
use nix::unistd::Pid;
use test_support::{
    Log, Served, WAIT, Zenity, bash, install_executable, listening, short_socket_dir, unique,
    wait_until,
};

const UNIT: &str = "claude-jail-test";
const SSH_FILTER: &str = env!("CARGO_BIN_EXE_ssh-filter");
const CLIENT: &str = env!("CARGO_BIN_EXE_claude-git-ssh");
const HOST_BLOB: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB";
const READ: &str = "git-upload-pack '/owner/r.git'";
const V2: &str = "version=2";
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

struct Relay {
    base: PathBuf,
    sock: PathBuf,
    relay: PathBuf,
    upstream: PathBuf,
    log: Log,
    server: Served,
    keys: Arc<AtomicU32>,
}

impl Relay {
    fn start() -> Self {
        Self::spawn(true, false, |_| {})
    }

    fn spawn(relay: bool, unlock: bool, setup: impl FnOnce(&mut Command)) -> Self {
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
        setup(&mut command);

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
        }
    }

    fn client(&self, args: &[&str], protocol: Option<&str>) -> Command {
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

    fn run(&self, command: &mut Command) -> Output {
        let mut child = command.spawn().unwrap();

        // Ssh may exit without reading, which closes the pipe before this write.
        match child.stdin.take().unwrap().write_all(b"hello\n") {
            Err(e) if e.kind() != io::ErrorKind::BrokenPipe => panic!("writing to ssh: {e}"),
            _ => {}
        }

        child.wait_with_output().unwrap()
    }

    fn file(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.base.join(name))
            .unwrap_or_default()
            .split_terminator('\0')
            .map(String::from)
            .collect()
    }

    fn ssh_args(&self) -> Vec<String> {
        self.file("args")
    }

    // Waits for a pid that parses, since the stub creates the file before it writes it.
    fn ssh_pid(&self) -> Pid {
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

    fn held(&self) -> (Child, Pid) {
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

fn string(value: &[u8]) -> Vec<u8> {
    [&(value.len() as u32).to_be_bytes()[..], value].concat()
}

fn host_argv(extra: &[&str], destination: &str, command: &str) -> Vec<String> {
    ["-F", "/jail/ssh_config"]
        .iter()
        .chain(&HOST_OPTIONS)
        .chain(extra)
        .chain(&["--", destination, command])
        .map(|arg| (*arg).to_owned())
        .collect()
}

// A relayed request as the client frames it, without its descriptors.
fn request() -> Vec<u8> {
    string(format!("{V2}\0git@git.example.com\0{READ}\0").as_bytes())
}

fn send(conn: &UnixStream, fds: &[RawFd]) {
    sendmsg::<()>(
        conn.as_raw_fd(),
        &[IoSlice::new(&request())],
        &[ControlMessage::ScmRights(fds)],
        MsgFlags::empty(),
        None,
    )
    .unwrap();
}

fn open_fds(pid: u32) -> usize {
    fs::read_dir(format!("/proc/{pid}/fd")).unwrap().count()
}

fn alive(pid: Pid) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}

#[test]
fn relays_a_read_with_the_host_argv_environment_and_stdio() {
    let f = Relay::start();
    let upstream = format!("SSH_AUTH_SOCK={}", f.upstream.display());

    for (args, extra, env, logged) in [
        (
            &[
                "-o",
                "SendEnv=GIT_PROTOCOL",
                "-6",
                "-p",
                "222",
                "git@git.example.com",
                READ,
            ][..],
            &["-o", "SendEnv=GIT_PROTOCOL", "-p", "222"][..],
            vec!["GIT_PROTOCOL=version=2", &upstream],
            "git.example.com:222 /owner/r.git",
        ),
        (
            &["git@git.example.com", "git-upload-pack 'owner/r.git'"],
            &[],
            vec![&upstream],
            "git.example.com:22 owner/r.git",
        ),
        (
            &["-4", "git@git.example.com", READ],
            &[],
            vec![&upstream],
            "git.example.com:22 /owner/r.git",
        ),
    ] {
        let out = f.run(&mut f.client(args, Some(V2)));
        let command = args.last().unwrap();
        let mut seen_env = f.file("env");

        seen_env.sort();
        assert_eq!(out.status.code(), Some(3), "{args:?}");
        assert_eq!(out.stdout, b"out:hello\n");
        assert_eq!(out.stderr, b"err:hello\n");
        assert_eq!(
            f.ssh_args(),
            host_argv(extra, "git@git.example.com", command)
        );
        assert_eq!(seen_env, env);
        assert!(f.log.logged(&format!("{UNIT} relay {logged} allowed")));
        assert!(f.file("fallback-args").is_empty());
    }
}

#[test]
fn passes_the_exit_status_on() {
    let f = Relay::start();
    let run = || {
        f.run(&mut f.client(&["git@git.example.com", READ], Some(V2)))
            .status
            .code()
    };

    fs::write(f.base.join("status"), "0").unwrap();
    assert_eq!(run(), Some(0));
    fs::write(f.base.join("signal"), "").unwrap();
    assert_eq!(run(), Some(128 + Signal::SIGTERM as i32));
}

#[test]
fn declined_read_runs_ssh_from_path_with_the_same_arguments() {
    let f = Relay::start();
    let args = [
        "-o",
        "SendEnv=GIT_PROTOCOL",
        "git@git.example.com",
        "git-receive-pack 'r.git'",
    ];

    let out = f.run(&mut f.client(&args, Some("version=2")));

    assert_eq!(out.status.code(), Some(7));
    assert_eq!(f.file("fallback-args"), args);
    assert!(f.ssh_args().is_empty());
    assert!(f.log.logged(&format!(
        "{UNIT} relay git@git.example.com git-receive-pack_'r.git' refused"
    )));

    fs::remove_file(f.base.join("fallback-args")).unwrap();
    assert_eq!(
        f.run(f.client(&[], None).arg("unlisted.example.com"))
            .status
            .code(),
        Some(7)
    );
    assert_eq!(f.file("fallback-args"), ["unlisted.example.com"]);
    assert!(
        f.log
            .logged(&format!("{UNIT} relay - unlisted.example.com refused"))
    );

    for (args, protocol, logged) in [
        (
            &["-p", "2222", "git@git.example.com", READ][..],
            Some(V2),
            "git@git.example.com:2222",
        ),
        (&["git@git.example.com", READ], None, "git@git.example.com"),
    ] {
        fs::remove_file(f.base.join("fallback-args")).unwrap();
        assert_eq!(f.run(&mut f.client(args, protocol)).status.code(), Some(7));
        assert_eq!(f.file("fallback-args"), args);
        assert!(f.log.last_log(&format!(
            "{UNIT} relay {logged} git-upload-pack_'/owner/r.git' refused"
        )));
    }

    assert!(f.ssh_args().is_empty());
}

#[test]
fn unreachable_relay_runs_ssh_from_path() {
    let f = Relay::start();
    let args = ["git@git.example.com", READ];

    for unset in [false, true] {
        let mut client = f.client(&args, None);

        if unset {
            client.env_remove("CLAUDE_SSH_FETCH_SOCK");
        } else {
            client.env("CLAUDE_SSH_FETCH_SOCK", f.base.join("absent.sock"));
        }

        fs::write(f.base.join("fallback-args"), "").unwrap();
        assert_eq!(f.run(&mut client).status.code(), Some(7));
        assert_eq!(f.file("fallback-args"), args);
    }

    assert!(f.ssh_args().is_empty());
}

#[test]
fn request_without_descriptors_is_declined() {
    let f = Relay::start();
    let body = format!("{V2}\0git@git.example.com\0{READ}\0");
    let mut conn = UnixStream::connect(&f.relay).unwrap();
    let mut reply = Vec::new();

    conn.write_all(&string(body.as_bytes())).unwrap();
    conn.read_to_end(&mut reply).unwrap();

    assert_eq!(reply, b"d");
    assert!(f.log.logged(&format!(
        "{UNIT} relay git@git.example.com git-upload-pack_'/owner/r.git' refused"
    )));
    assert!(f.ssh_args().is_empty());
}

#[test]
fn extra_descriptors_are_closed() {
    let f = Relay::start();
    let open = || open_fds(f.server.child.id());
    let before = open();
    let null: Vec<_> = (0..6)
        .map(|_| fs::File::open("/dev/null").unwrap())
        .collect();
    let raw: Vec<_> = null.iter().map(AsRawFd::as_raw_fd).collect();
    let conn = UnixStream::connect(&f.relay).unwrap();
    let mut reply = Vec::new();

    send(&conn, &raw);
    (&conn).read_to_end(&mut reply).unwrap();

    assert_eq!(reply, [&b"x"[..], &3_i32.to_be_bytes()].concat());
    assert!(wait_until(|| open() == before, 5), "{} != {before}", open());
}

#[test]
fn descriptors_past_the_limit_are_closed_and_declined() {
    let f = Relay::spawn(true, false, |command| {
        // SAFETY: the closure runs between fork and exec and only calls setrlimit.
        unsafe {
            command.pre_exec(|| {
                let limit = libc::rlimit {
                    rlim_cur: 48,
                    rlim_max: 48,
                };

                if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) == 0 {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            });
        }
    });
    let open = || open_fds(f.server.child.id());
    let before = open();
    let null = fs::File::open("/dev/null").unwrap();
    let conn = UnixStream::connect(&f.relay).unwrap();
    let mut reply = Vec::new();

    send(&conn, &[null.as_raw_fd(); 200]);
    (&conn).read_to_end(&mut reply).unwrap();

    assert_eq!(reply, b"d");
    assert!(wait_until(|| open() == before, 5), "{} != {before}", open());
    assert_eq!(
        f.run(&mut f.client(&["git@git.example.com", READ], Some(V2)))
            .status
            .code(),
        Some(3)
    );
}

#[test]
fn silent_client_is_declined_after_the_request_timeout() {
    let f = Relay::start();
    let conn = UnixStream::connect(&f.relay).unwrap();
    let mut reply = Vec::new();

    conn.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    (&conn).read_to_end(&mut reply).unwrap();

    assert_eq!(reply, b"d");
    assert!(f.log.logged(&format!("{UNIT} relay - - refused")));
}

#[test]
fn data_after_the_request_counts_as_a_client_that_left() {
    let f = Relay::start();
    let (stdin, _writer) = io::pipe().unwrap();
    let null = fs::File::open("/dev/null").unwrap();
    let mut conn = UnixStream::connect(&f.relay).unwrap();

    send(
        &conn,
        &[stdin.as_raw_fd(), null.as_raw_fd(), null.as_raw_fd()],
    );
    drop(stdin);

    let ssh = f.ssh_pid();

    conn.write_all(b"x").unwrap();
    drop(conn);

    assert!(wait_until(|| !alive(ssh), 5));
}

#[test]
fn client_that_left_during_the_unlock_wait_runs_no_ssh() {
    let f = Relay::spawn(true, true, |_| {});

    f.keys.store(0, Ordering::SeqCst);

    let mut client = f
        .client(&["git@git.example.com", READ], Some(V2))
        .spawn()
        .unwrap();
    let _stdin = client.stdin.take();

    assert!(wait_until(|| f.base.join("launches").exists(), 5));
    client.kill().unwrap();
    client.wait().unwrap();

    assert!(!wait_until(|| f.base.join("args").exists(), 3));
    assert!(!f.log.lines().iter().any(|line| line.ends_with(" allowed")));
}

#[test]
fn locked_agent_starts_the_unlock_program_before_ssh_runs() {
    let f = Relay::spawn(true, true, |_| {});

    f.keys.store(0, Ordering::SeqCst);

    let mut child = f
        .client(&["git@git.example.com", READ], Some(V2))
        .spawn()
        .unwrap();

    assert!(wait_until(|| f.base.join("launches").exists(), 5));
    assert!(f.ssh_args().is_empty());
    f.keys.store(1, Ordering::SeqCst);
    child.stdin.take().unwrap().write_all(b"hello\n").unwrap();

    let out = child.wait_with_output().unwrap();

    assert_eq!(out.status.code(), Some(3));
    assert_eq!(out.stdout, b"out:hello\n");
    assert!(f.log.logged(&format!("{UNIT} unlock - - key-seen")));
    assert_eq!(
        fs::read_to_string(f.base.join("launches")).unwrap(),
        "launched\n"
    );
}

#[test]
fn ssh_dies_with_its_client() {
    let f = Relay::start();
    let (mut client, ssh) = f.held();
    // Held open, so the stub cannot end on its own by reading end of file.
    let _stdin = client.stdin.take();

    client.kill().unwrap();
    client.wait().unwrap();

    assert!(wait_until(|| !alive(ssh), 5));
}

#[test]
fn shutdown_kills_ssh_and_removes_both_sockets() {
    let mut f = Relay::start();
    let (_client, ssh) = f.held();

    kill(Pid::from_raw(f.server.child.id() as i32), Signal::SIGTERM).unwrap();

    assert_eq!(f.server.child.wait().unwrap().code(), Some(0));
    assert!(wait_until(|| !alive(ssh), 5));
    assert!(!f.sock.exists());
    assert!(!f.relay.exists());
}

#[test]
fn relay_socket_is_private_to_the_owner() {
    let f = Relay::start();

    assert_eq!(fs::metadata(&f.relay).unwrap().mode() & 0o777, 0o700);
}

#[test]
fn without_relay_flag_no_relay_socket() {
    let f = Relay::spawn(false, false, |_| {});
    let mut names: Vec<_> = fs::read_dir(f.sock.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();

    names.sort();
    assert_eq!(names, ["filter.sock", "upstream.sock"]);
}

#[test]
fn relay_flags_come_together() {
    let base = [
        "--zenity",
        "z",
        "--prompt-timeout",
        "60",
        "--known-hosts",
        "/nonexistent",
        "auto",
        "a",
        "b",
        "c",
        "d",
    ];
    let status = |flags: &[&str]| {
        Command::new(SSH_FILTER)
            .args(flags)
            .args(base)
            .output()
            .unwrap()
            .status
            .code()
    };

    for flags in [
        &["--relay", "r"][..],
        &["--relay", "r", "--ssh", "/s"],
        &["--relay", "r", "--ssh-config", "/c"],
        &["--ssh", "/s", "--ssh-config", "/c"],
        &["--ssh", "/s"],
        &["--relay", "r", "--ssh", "s", "--ssh-config", "/c"],
        &["--relay", "r", "--ssh", "/s", "--ssh-config", "c"],
    ] {
        assert_eq!(status(flags), Some(2), "{flags:?}");
    }

    // Past the usage check, the missing known hosts file ends it.
    assert_eq!(
        status(&["--relay", "r", "--ssh", "/s", "--ssh-config", "/c"]),
        Some(1)
    );
}
