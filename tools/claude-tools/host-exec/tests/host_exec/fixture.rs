use std::io::{BufReader, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs, process};

use test_support::{
    Log, Served, Tmux, WAIT, Zenity, bash, listening, short_socket_dir, unique, wait_until,
};

pub(crate) const UNIT: &str = "claude-jail-test";
pub(crate) const PROMPT_TIMEOUT: &str = "45";
pub(crate) const HOST_EXEC: &str = env!("CARGO_BIN_EXE_host-exec");
pub(crate) const HOST_RUN: &str = env!("CARGO_BIN_EXE_host-run");
pub(crate) const REASON: &str = "Check the host for the test";
pub(crate) const DENIED: &str = "host-run: denied or not answered in time\n";
type Reply = (Option<i32>, String, String);
type Run = (i32, String, String);

pub(crate) struct Broker {
    pub(crate) root: PathBuf,
    pub(crate) sock: PathBuf,
    pub(crate) zenity: Zenity,
    pub(crate) tmux: Tmux,
    pub(crate) log: Log,
    pub(crate) server: Served,
}

impl Broker {
    pub(crate) fn start() -> Self {
        Self::spawn(&bash(), |_, _| {})
    }

    pub(crate) fn spawn(bash_path: &Path, setup: impl FnOnce(&Path, &mut Command)) -> Self {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(unique("host-exec"));

        for name in ["root", "extra", "other"] {
            fs::create_dir_all(base.join(name)).unwrap();
        }

        let sockets = short_socket_dir(&base);
        let base = fs::canonicalize(base).unwrap();
        let root = base.join("root");
        let sock = sockets.join("broker.sock");
        let zenity = Zenity::install(&base);
        let tmux = Tmux::install(&base);
        let mut command = Command::new(HOST_EXEC);

        command
            .arg("serve")
            .arg("--zenity")
            .arg(zenity.path())
            .arg("--prompt-timeout")
            .arg(PROMPT_TIMEOUT)
            .arg("--bash")
            .arg(bash_path)
            .arg(&sock)
            .arg(UNIT)
            .arg(&root)
            .arg(base.join("extra"))
            .env("DISPLAY", ":test")
            .env("XDG_RUNTIME_DIR", &sockets)
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        setup(&base, &mut command);
        let mut server = command.spawn().unwrap();
        let log = Log::capture(&mut server);
        assert!(
            wait_until(|| listening(&sock), WAIT),
            "the broker did not start"
        );
        Self {
            root,
            sock,
            zenity,
            tmux,
            log,
            server: Served::new(server, [base, sockets]),
        }
    }

    pub(crate) fn start_in_terminal(flag: bool) -> Self {
        Self::spawn(&bash(), |base, command| {
            command
                .env("CLAUDE_JAIL_TMUX", "1")
                .env("CLAUDE_JAIL_DIR", "/srv")
                .env("TMUX", "/tmux/test,1,0")
                .env("TMUX_PANE", "%1")
                .env("CLAUDE_PROMPT_DISPLAY", "/run/display")
                .env("CLAUDE_PROMPT_ORIGIN", "app");

            if flag {
                command.arg("--tmux").arg(base.join("tmux"));
            }
        })
    }

    pub(crate) fn path(&self, name: &str) -> String {
        format!("{}/{name}", self.root.display())
    }

    pub(crate) fn root(&self) -> String {
        self.root.display().to_string()
    }

    pub(crate) fn connect(&self, raw: &[u8]) -> UnixStream {
        let mut conn = UnixStream::connect(&self.sock).unwrap();

        // The broker may refuse a connection without reading, which closes it before this write.
        match conn.write_all(raw) {
            Err(e) if e.kind() != ErrorKind::BrokenPipe => panic!("writing to the broker: {e}"),
            _ => {}
        }

        conn
    }

    pub(crate) fn exchange(&self, raw: &[u8]) -> Reply {
        let mut reader = BufReader::new(self.connect(raw));
        let (mut out, mut err) = (Vec::new(), Vec::new());

        while let Some((tag, payload)) = next_frame(&mut reader) {
            match tag {
                b'x' => {
                    let code = i32::from_be_bytes(payload.try_into().unwrap());

                    return (Some(code), text(&out), text(&err));
                }
                b'o' => out.extend(payload),
                _ => err.extend(payload),
            }
        }

        (None, text(&out), text(&err))
    }

    pub(crate) fn client(&self, cmd: &str) -> Command {
        let mut command = Command::new(HOST_RUN);

        command
            .args(["--reason", REASON, cmd])
            .current_dir(&self.root)
            .env("CLAUDE_HOST_EXEC_SOCK", &self.sock);

        command
    }

    pub(crate) fn host_run(&self, cmd: &str) -> Run {
        finished(self.client(cmd).output().unwrap())
    }
}

pub(crate) fn request(cmd: &str, cwd: &str) -> Vec<u8> {
    line(serde_json::json!({ "cmd": cmd, "cwd": cwd, "reason": REASON }))
}

pub(crate) fn line(value: serde_json::Value) -> Vec<u8> {
    format!("{value}\n").into_bytes()
}

pub(crate) fn next_frame(reader: &mut impl Read) -> Option<(u8, Vec<u8>)> {
    let mut head = [0; 5];

    reader.read_exact(&mut head).ok()?;

    let [tag, len @ ..] = head;
    let mut payload = vec![0; u32::from_be_bytes(len) as usize];

    reader.read_exact(&mut payload).ok()?;

    Some((tag, payload))
}

pub(crate) fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

pub(crate) fn finished(output: process::Output) -> Run {
    (
        output.status.code().unwrap(),
        text(&output.stdout),
        text(&output.stderr),
    )
}

pub(crate) fn run(code: i32, out: &str, err: &str) -> Run {
    (code, out.into(), err.into())
}

pub(crate) fn reply(code: i32, out: &str, err: &str) -> Reply {
    (Some(code), out.into(), err.into())
}
