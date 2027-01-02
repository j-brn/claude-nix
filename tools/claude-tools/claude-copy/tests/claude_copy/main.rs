//! Checks of the program in the popup of a real tmux server with a client on a real terminal.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command, Output, Stdio};
use std::{env, str};

use serde_json::json;
use test_support::{WAIT, short_socket_dir, unique, wait_until};

const TRANSCRIPT: &str = ".claude/projects/demo/01234567-89ab-cdef-0123-456789abcdef.jsonl";
const TEXT: &str = "if true; then\n\techo 'ä'  \nfi";
const BASE64: &str = "aWYgdHJ1ZTsgdGhlbgoJZWNobyAnw6QnICAKZmk=";

fn tmux_program() -> PathBuf {
    env::split_paths(&env::var_os("PATH").unwrap())
        .map(|dir| dir.join("tmux"))
        .find(|path| path.is_file())
        .expect("tmux on PATH")
}

/// A home directory with a transcript, and the tmux servers beside it.
struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let home = Self(short_socket_dir(Path::new(&unique("claude-copy"))));
        let text = format!("Run this:\n\n```sh\n{TEXT}\n```\n\nSee https://a.example/x.");
        let answer = json!({
            "type": "assistant",
            "isSidechain": false,
            "message": {"content": [{"type": "text", "text": text}]},
        });

        home.write(TRANSCRIPT, &format!("{answer}\n"));
        home
    }

    /// Writes the hint of the session whose process in the pane is `pane`.
    fn hint(&self, pane: &str) {
        self.write(
            &format!(".claude/copy/claude-jail-{pane}"),
            self.0.join(TRANSCRIPT).to_str().unwrap(),
        );
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.0.join(path);

        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A tmux server with one client on a terminal, both gone when the test ends.
struct Server {
    socket: PathBuf,
    log: PathBuf,
    terminal: Child,
}

impl Server {
    /// Starts the server `name`, whose client has `outer` as the server of its own terminal.
    fn start(home: &Home, name: &str, outer: Option<&Self>) -> Self {
        let socket = home.0.join(name);
        let log = home.0.join(format!("{name}.log"));
        let attach = format!(
            "stty cols 80 rows 24; exec tmux -u -S '{}' attach",
            socket.display()
        );
        let started = tmux(
            &socket,
            &["-f", "/dev/null", "new-session", "-d", "sleep 1000"],
        );

        assert!(started.status.success(), "{started:?}");
        tmux(&socket, &["set-option", "-s", "escape-time", "0"]);

        let mut script = Command::new("script");

        script
            .args(["-qfec", &attach, "/dev/null"])
            .env("TERM", "xterm-256color")
            .env("SHELL", test_support::bash())
            .env_remove("TMUX")
            .env_remove("CLAUDE_COPY_TMUX");

        if let Some(outer) = outer {
            script.env("CLAUDE_COPY_TMUX", outer.address());
        }

        let server = Self {
            socket,
            terminal: script
                .stdin(Stdio::piped())
                .stdout(File::create(&log).unwrap())
                .spawn()
                .unwrap(),
            log,
        };

        assert!(wait_until(
            || !server.client("#{client_pid}").is_empty(),
            WAIT
        ));

        home.hint(&server.pane());

        server
    }

    /// The process id of its pane.
    fn pane(&self) -> String {
        self.ask(&["list-panes", "-a", "-F", "#{pane_pid}"])
    }

    fn client(&self, format: &str) -> String {
        self.ask(&["list-clients", "-F", format])
    }

    fn ask(&self, args: &[&str]) -> String {
        let output = tmux(&self.socket, args);

        str::from_utf8(&output.stdout)
            .unwrap()
            .trim_end_matches('\n')
            .into()
    }

    /// The value of `TMUX` in this server.
    fn address(&self) -> String {
        self.ask(&["display-message", "-p", "#{socket_path},#{pid},0"])
    }

    /// Opens the popup as the key does, for the client with the process id `client`.
    fn popup(&self, home: &Home, client: &str) -> Child {
        Command::new("tmux")
            .arg("-S")
            .arg(&self.socket)
            .args(["display-popup", "-E", "-w", "90%", "-h", "80%", "-c"])
            .arg(self.client("#{client_name}"))
            .args(["--", "env", "-i", "TERM=tmux-256color"])
            .arg(format!("HOME={}", home.0.display()))
            .arg(format!("TMUX={}", self.address()))
            .arg(env!("CARGO_BIN_EXE_claude-copy"))
            .arg("--tmux")
            .arg(tmux_program())
            .args([client, &self.pane()])
            .env_remove("TMUX")
            .spawn()
            .unwrap()
    }

    fn press(&mut self, keys: &[u8]) {
        self.terminal
            .stdin
            .as_mut()
            .unwrap()
            .write_all(keys)
            .unwrap();
    }

    fn shows(&self, text: &str) -> bool {
        wait_until(
            || String::from_utf8_lossy(&fs::read(&self.log).unwrap()).contains(text),
            WAIT,
        )
    }

    fn buffers(&self) -> String {
        self.ask(&["list-buffers"])
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        tmux(&self.socket, &["kill-server"]);

        let _ = self.terminal.kill();
        let _ = self.terminal.wait();
    }
}

fn tmux(socket: &Path, args: &[&str]) -> Output {
    Command::new("tmux")
        .arg("-uS")
        .arg(socket)
        .args(args)
        .env_remove("TMUX")
        .output()
        .unwrap()
}

#[test]
fn enter_copies_the_exact_text_to_the_terminal_of_the_client() {
    let home = Home::new();
    let mut server = Server::start(&home, "own", None);

    server.ask(&["set-option", "@claude-name", "demo/ü\n1 x"]);

    let mut popup = server.popup(&home, &server.client("#{client_pid}"));

    assert!(server.shows("without bracketed paste"));
    assert!(server.shows(r#""demo/\u00fc?1 x""#));
    server.press(b"\r");
    assert!(popup.wait().unwrap().success());
    assert_eq!(server.ask(&["show-buffer"]), TEXT);
    assert!(server.shows(&format!("\x1b]52;;{BASE64}")));
}

#[test]
fn a_client_inside_another_server_copies_to_the_outer_terminal() {
    let home = Home::new();
    let outer = Server::start(&home, "outer", None);
    let mut inner = Server::start(&home, "inner", Some(&outer));
    let mut popup = inner.popup(&home, &inner.client("#{client_pid}"));

    assert!(inner.shows("without bracketed paste"));
    inner.press(b"j\r");
    assert!(popup.wait().unwrap().success());
    assert_eq!(outer.ask(&["show-buffer"]), "https://a.example/x");
    assert!(outer.shows("\x1b]52;;aHR0cHM6Ly9hLmV4YW1wbGUveA=="));
    assert_eq!(inner.buffers(), "");
}

#[test]
fn escape_and_f5_close_without_copying() {
    for key in [&b"\x1b"[..], b"\x1b[15~"] {
        let home = Home::new();
        let mut server = Server::start(&home, "own", None);
        let mut popup = server.popup(&home, &server.client("#{client_pid}"));

        assert!(server.shows("without bracketed paste"));
        server.press(key);
        assert!(popup.wait().unwrap().success());
        assert_eq!(server.buffers(), "");
    }
}

#[test]
fn a_failure_stays_until_a_key_is_pressed() {
    let home = Home::new();
    let mut server = Server::start(&home, "own", None);
    // This process is no client of the server.
    let mut popup = server.popup(&home, &process::id().to_string());

    assert!(server.shows("without bracketed paste"));
    server.press(b"\r");
    assert!(server.shows("nothing was copied"));
    assert!(popup.try_wait().unwrap().is_none());
    server.press(b"x");
    assert_eq!(popup.wait().unwrap().code(), Some(1));
    assert_eq!(server.buffers(), "");
}

#[test]
fn a_process_that_is_no_client_does_not_lead_to_an_outer_server() {
    let home = Home::new();
    let outer = Server::start(&home, "outer", None);
    let mut inner = Server::start(&home, "inner", None);
    let mut other = Command::new("sleep")
        .arg("1000")
        .env("CLAUDE_COPY_TMUX", outer.address())
        .spawn()
        .unwrap();
    let mut popup = inner.popup(&home, &other.id().to_string());

    assert!(inner.shows("without bracketed paste"));
    inner.press(b"\r");
    assert!(inner.shows("nothing was copied"));
    inner.press(b"x");
    assert_eq!(popup.wait().unwrap().code(), Some(1));
    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!(outer.buffers(), "");
}

#[test]
fn a_session_without_a_hint_or_an_answer_gets_a_message() {
    let home = Home::new();
    let mut server = Server::start(&home, "own", None);
    let hint = home
        .0
        .join(format!(".claude/copy/claude-jail-{}", server.pane()));

    home.write(TRANSCRIPT, "{}\n");

    for message in ["no code block", "must be restarted"] {
        let mut popup = server.popup(&home, &server.client("#{client_pid}"));

        assert!(server.shows(message));
        server.press(b" ");
        assert_eq!(popup.wait().unwrap().code(), Some(1));
        // Only the second round is without the hint.
        let _ = fs::remove_file(&hint);
    }
}
