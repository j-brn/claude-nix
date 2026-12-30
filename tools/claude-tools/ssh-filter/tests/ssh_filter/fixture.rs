use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::{env, fs, mem, thread};

use test_support::{
    Log, Served, Tmux, WAIT, Zenity, bash, install_executable, listening, short_socket_dir, unique,
    wait_until,
};

pub(crate) const UNIT: &str = "claude-jail-test";
pub(crate) const PROMPT_TIMEOUT: &str = "45";
pub(crate) const PHRASE: &str = "blue heron 42";
pub(crate) const SSH_FILTER: &str = env!("CARGO_BIN_EXE_ssh-filter");
pub(crate) const IDENTITIES_ANSWER: u8 = 12;
pub(crate) const SIGN_RESPONSE: u8 = 14;
pub(crate) const PUBLICKEY: &[u8] = b"publickey";
pub(crate) const HOSTBOUND: &[u8] = b"publickey-hostbound-v00@openssh.com";

// Fingerprints and base64 blobs of key(), host_key(1), host_key(2) and
// rsa_host_key(), computed independently of the filter.
pub(crate) const FINGERPRINT: &str = "SHA256:kmYcvdi2GkPeWxB6XLjrZB8JHsy2Hm8luHMFp9GMvqk";
const HOST_BLOB: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB";
const RSA_BLOB: &str = "AAAAB3NzaC1yc2EAAAADAQABAAAAEKurq6urq6urq6urq6urq6s=";

// The test process is not in the unit's cgroup, so no process of the chain is read.
const NO_PEER: &str = "Written by the session, not checked; only <bracketed> text is the host's:\n\
                       <reason> <none stated: decide from the command lines below>\n\
                       <command> <none found in the jail>";

pub(crate) struct Filter {
    pub(crate) sock: PathBuf,
    pub(crate) zenity: Zenity,
    pub(crate) tmux: Tmux,
    pub(crate) log: Log,
    pub(crate) server: Served,
    seen: Arc<Mutex<Vec<Vec<u8>>>>,
    keys: Arc<Mutex<Vec<u32>>>,
    launches: PathBuf,
}

impl Filter {
    pub(crate) fn start(mode: &str) -> Self {
        Self::spawn(mode, "/repo", None, |_, _, _| {})
    }

    pub(crate) fn start_in_terminal(mode: &str) -> Self {
        Self::spawn(mode, "/repo", None, in_terminal)
    }

    pub(crate) fn start_unlocking(timeout: &str) -> Self {
        Self::spawn("confirm", "/repo", Some(timeout), |_, _, _| {})
    }

    pub(crate) fn start_with_screen(timeout: &str) -> Self {
        Self::spawn("confirm", "/repo", Some(timeout), with_phrase)
    }

    pub(crate) fn spawn(
        mode: &str,
        git_root: &str,
        unlock: Option<&str>,
        setup: impl FnOnce(&mut Command, &Tmux, &Path),
    ) -> Self {
        let known_hosts = format!(
            "# a comment\n\n#comment ssh-ed25519 {HOST_BLOB}\n@revoked ssh-ed25519 {HOST_BLOB}\n\
             |1|c2FsdA==|aGFzaA== ssh-ed25519 {HOST_BLOB}\nbroken.example.com ssh-ed25519 !!!\n\
             git.example.com,[git.example.com]:222 ssh-ed25519 {HOST_BLOB}\n\
             \tmirror.example.com  ssh-ed25519\t{HOST_BLOB} a trailing comment\n\
             rsa.example.com ssh-rsa {RSA_BLOB}\n"
        );

        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(unique("ssh-filter"));

        fs::create_dir_all(&base).unwrap();

        let sockets = short_socket_dir(&base);

        let sock = sockets.join("filter.sock");
        let upstream = sockets.join("upstream.sock");
        let zenity = Zenity::install(&base);
        let tmux = Tmux::install(&base);
        let hosts = base.join("known_hosts");

        fs::write(&hosts, known_hosts).unwrap();

        let seen = Arc::new(Mutex::new(Vec::new()));
        let keys = Arc::new(Mutex::new(vec![1]));
        let launches = base.join("launches");

        serve_upstream(
            UnixListener::bind(&upstream).unwrap(),
            Arc::clone(&seen),
            Arc::clone(&keys),
        );

        let mut command = Command::new(SSH_FILTER);

        if unlock.is_some() {
            let program = base.join("unlock");

            install_executable(
                &program,
                &format!(
                    "#!{}\nmapfile -d '' vars < /proc/self/environ\n\
                     printf '%s\\n' \"${{vars[@]}}\" > '{launches}.env'\n\
                     if [[ ! $CLAUDE_UNLOCK_STDIN ]]; then echo $# >> '{launches}'; exit; fi\n\
                     IFS= read -r -d '' input\necho \"stdin $# ${{#input}}\" >> '{launches}'\n\
                     exit \"$(< '{launches}.status')\"\n",
                    bash().display(),
                    launches = launches.display()
                ),
            );
            fs::write(launches.with_extension("status"), "4").unwrap();
            command.arg("--unlock").arg(program);
        }

        command
            .arg("--zenity")
            .arg(zenity.path())
            .arg("--prompt-timeout")
            .arg(unlock.unwrap_or(PROMPT_TIMEOUT))
            .arg("--known-hosts")
            .arg(&hosts)
            .arg(mode)
            .arg(&sock)
            .arg(&upstream)
            .arg(UNIT)
            .arg(git_root)
            .env("DISPLAY", ":test")
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        setup(&mut command, &tmux, &sockets);

        let mut server = command.spawn().unwrap();
        let log = Log::capture(&mut server);
        assert!(
            wait_until(|| listening(&sock), WAIT),
            "the filter did not start"
        );

        Self {
            sock,
            zenity,
            tmux,
            log,
            server: Served::new(server, [base, sockets]),
            seen,
            keys,
            launches,
        }
    }

    pub(crate) fn take_seen(&self) -> Vec<Vec<u8>> {
        mem::take(&mut *self.seen.lock().unwrap())
    }

    pub(crate) fn seen_count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    // The upstream lists as many keys as the first count, which it drops while others follow.
    pub(crate) fn set_keys(&self, counts: &[u32]) {
        *self.keys.lock().unwrap() = counts.to_vec();
    }

    // The status of the unlock program when it gets its password on stdin, 4 unless set.
    pub(crate) fn set_unlock_status(&self, status: &str) {
        fs::write(self.launches.with_extension("status"), status).unwrap();
    }

    pub(crate) fn remove_unlock_program(&self) {
        fs::remove_file(self.launches.with_file_name("unlock")).unwrap();
    }

    // The argument count of each start of the unlock program, and for one that takes the password on
    // stdin `stdin`, that count and the length of what it got.
    pub(crate) fn launches(&self) -> Vec<String> {
        fs::read_to_string(&self.launches)
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    // The environment the unlock program was last started with, sorted.
    pub(crate) fn launch_env(&self) -> Vec<String> {
        let mut vars: Vec<String> = fs::read_to_string(self.launches.with_extension("env"))
            .unwrap()
            .lines()
            .map(String::from)
            .collect();

        vars.sort();

        vars
    }

    pub(crate) fn send_listing(&self) -> UnixStream {
        let mut conn = UnixStream::connect(&self.sock).unwrap();

        conn.write_all(&string(&[11])).unwrap();

        conn
    }

    pub(crate) fn exchange(&self, raw: &[u8]) -> Vec<u8> {
        let mut conn = UnixStream::connect(&self.sock).unwrap();
        let mut reply = Vec::new();

        conn.write_all(raw).unwrap();
        conn.shutdown(Shutdown::Write).unwrap();
        conn.read_to_end(&mut reply).unwrap();

        reply
    }

    pub(crate) fn request(&self, body: &[u8]) -> u8 {
        // Kept open until the reply, since a prompt takes a half-closed client for one that left.
        let mut conn = UnixStream::connect(&self.sock).unwrap();

        conn.write_all(&string(body)).unwrap();

        read_reply(&mut conn)[0]
    }

    pub(crate) fn assert_passes(&self, body: &[u8]) {
        assert_ne!(self.request(body), 5);
        assert_eq!(self.take_seen(), [body]);
    }

    pub(crate) fn assert_refused(&self, body: &[u8]) {
        assert_eq!(self.request(body), 5);
        assert_eq!(self.take_seen(), Vec::<Vec<u8>>::new());
    }
}

pub(crate) fn in_terminal(command: &mut Command, tmux: &Tmux, runtime: &Path) {
    command
        .arg("--tmux")
        .arg(tmux.path())
        .env("CLAUDE_JAIL_TMUX", "1")
        .env("TMUX", "/tmux/test,1,0")
        .env("TMUX_PANE", "%3")
        .env("XDG_RUNTIME_DIR", runtime)
        .env_remove("CLAUDE_PROMPT_DISPLAY")
        .env_remove("CLAUDE_PROMPT_ORIGIN");
}

// The filter knows a grant file, which is not there yet, at the path this returns.
pub(crate) fn with_push_grant(command: &mut Command, sockets: &Path) -> PathBuf {
    let grant = sockets.join("grant");

    command.arg("--push-grant").arg(&grant);
    grant
}

pub(crate) fn with_phrase(command: &mut Command, tmux: &Tmux, runtime: &Path) {
    let phrase = runtime.join("phrase");

    fs::write(&phrase, format!("{PHRASE}\n")).unwrap();
    fs::set_permissions(&phrase, fs::Permissions::from_mode(0o600)).unwrap();
    in_terminal(command, tmux, runtime);
    command.arg("--unlock-phrase").arg(phrase);
}

// The filter breaks its sentence at spaces into rows of at most 74 characters, so zenity need
// not wrap it.
pub(crate) fn prompt(rows: &[String]) -> String {
    format!("{}\n{NO_PEER}", rows.join("\n"))
}

pub(crate) fn asks() -> String {
    format!("Claude jail {UNIT} in /repo asks to use SSH key")
}

fn serve_upstream(
    listener: UnixListener,
    seen: Arc<Mutex<Vec<Vec<u8>>>>,
    keys: Arc<Mutex<Vec<u32>>>,
) {
    thread::spawn(move || {
        for conn in listener.incoming() {
            let mut conn = conn.unwrap();
            let mut head = [0; 4];

            conn.read_exact(&mut head).unwrap();

            let mut body = vec![0; u32::from_be_bytes(head) as usize];

            conn.read_exact(&mut body).unwrap();

            let reply = if body[0] == 11 {
                let mut keys = keys.lock().unwrap();
                let count = keys[0];

                if keys.len() > 1 {
                    keys.remove(0);
                }

                listing(count)
            } else {
                [&[SIGN_RESPONSE][..], &string(b"signature")].concat()
            };

            seen.lock().unwrap().push(body);
            conn.write_all(&string(&reply)).unwrap();
        }
    });
}

pub(crate) fn read_reply(conn: &mut UnixStream) -> Vec<u8> {
    let mut head = [0; 4];

    conn.read_exact(&mut head).unwrap();

    let mut body = vec![0; u32::from_be_bytes(head) as usize];

    conn.read_exact(&mut body).unwrap();

    body
}

pub(crate) fn listing(keys: u32) -> Vec<u8> {
    let mut reply = [&[IDENTITIES_ANSWER][..], &keys.to_be_bytes()].concat();

    for fill in 0..keys {
        reply.extend(string(&host_key(fill as u8)));
        reply.extend(string(b"comment"));
    }

    reply
}

pub(crate) fn key() -> Vec<u8> {
    host_key(0)
}

pub(crate) fn host_key(fill: u8) -> Vec<u8> {
    [&string(b"ssh-ed25519")[..], &string(&[fill; 32])].concat()
}

pub(crate) fn string(value: &[u8]) -> Vec<u8> {
    [&(value.len() as u32).to_be_bytes()[..], value].concat()
}

pub(crate) fn sshsig(namespace: &[u8]) -> Vec<u8> {
    [
        &b"SSHSIG"[..],
        &string(namespace),
        &string(b""),
        &string(b"sha512"),
        &string(&[0; 64]),
    ]
    .concat()
}

pub(crate) fn login(user: &[u8], method: &[u8], extra: &[u8]) -> Vec<u8> {
    hostbound_login(user, method, &host_key(1), extra)
}

pub(crate) fn hostbound_login(user: &[u8], method: &[u8], host: &[u8], extra: &[u8]) -> Vec<u8> {
    let mut data = [
        &string(&[0; 32])[..],
        &[50],
        &string(user),
        &string(b"ssh-connection"),
        &string(method),
        &[1],
        &string(b"ssh-ed25519"),
        &string(&key()),
    ]
    .concat();

    if method == HOSTBOUND {
        data.extend(string(host));
    }

    data.extend(extra);

    data
}

pub(crate) fn git_login() -> Vec<u8> {
    login(b"git", PUBLICKEY, b"")
}

pub(crate) fn sign(data: &[u8], trailing: &[u8]) -> Vec<u8> {
    [&[13][..], &string(&key()), &string(data), &[0; 4], trailing].concat()
}

pub(crate) fn git_signature() -> Vec<u8> {
    sign(&sshsig(b"git"), b"")
}
