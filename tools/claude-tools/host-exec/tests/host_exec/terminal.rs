use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::thread::{self, ScopedJoinHandle};
use std::time::Duration;
use std::{array, fs};

use test_support::{WAIT, bash, install_executable, short_socket_dir, unique, wait_until};

use crate::fixture::{Broker, DENIED, reply, run};
use crate::job;
use crate::unlock::{PHRASE, WAITS, with_unlock};

// Longer than the second without a key after which a prompt takes an answer.
const QUIET: Duration = Duration::from_millis(1500);

/// A tmux server whose one pane, in place of Claude, writes the keys it gets to a file.
struct Server {
    dir: PathBuf,
}

impl Server {
    fn start() -> Self {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(unique("terminal"));

        fs::create_dir_all(&base).unwrap();

        let server = Self {
            dir: short_socket_dir(&base),
        };
        let started = server
            .command()
            .args(["-f", "/dev/null", "new-session", "-d", "-s", "claude", "--"])
            .arg(bash())
            .arg("-c")
            .arg(format!(
                "stty raw; exec cat > '{}'",
                server.keys().display()
            ))
            .args([";", "set-option", "-g", "detach-on-destroy", "on"])
            .status()
            .unwrap();

        assert!(started.success());

        server
    }

    fn command(&self) -> Command {
        let mut command = Command::new("tmux");

        command
            .args(["-u", "-S"])
            .arg(self.dir.join("tmux.sock"))
            .env_remove("TMUX");

        command
    }

    fn keys(&self) -> PathBuf {
        self.dir.join("keys")
    }

    fn typed(&self) -> usize {
        fs::read(self.keys()).unwrap_or_default().len()
    }

    fn tmux(&self, args: &[&str]) -> String {
        let out = self.command().args(args).output().unwrap();

        String::from_utf8(out.stdout).unwrap()
    }

    // The pane of a new server is always `%0`.
    fn variable(&self) -> String {
        self.tmux(&[
            "display-message",
            "-p",
            "-t",
            "%0",
            "#{socket_path},#{pid},0",
        ])
        .trim_end()
        .to_string()
    }

    fn attach(&self, session: &str, keys: &[u8]) -> Terminal {
        let attach = format!(
            "stty cols 120 rows 50; exec tmux -u -S '{}' attach -t '{session}'",
            self.dir.join("tmux.sock").display()
        );
        let mut script = Command::new("script")
            .args(["-qfec", &attach, "/dev/null"])
            .env("TERM", "xterm-256color")
            .env("SHELL", bash())
            .env_remove("TMUX")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut terminal = Terminal {
            keys: script.stdin.take().unwrap(),
            script,
        };

        terminal.press(keys);

        terminal
    }

    /// Attaches a control mode client, which reads its commands from the returned process's stdin.
    fn control(&self) -> Terminal {
        let mut script = self
            .command()
            .args(["-C", "attach", "-t", "=claude"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let control = Terminal {
            keys: script.stdin.take().unwrap(),
            script,
        };

        assert!(wait_until(
            || self
                .tmux(&["list-clients", "-F", "#{client_control_mode}"])
                .contains('1'),
            WAIT
        ));

        control
    }

    /// Opens a second window with a client of `child` in it, like the meta session's view.
    fn view(&self, child: &Self) {
        let socket = child.dir.join("tmux.sock");

        self.tmux(&[
            "new-window",
            "-t",
            "=claude:",
            "env",
            "-u",
            "TMUX",
            "tmux",
            "-u",
            "-S",
            socket.to_str().unwrap(),
            "attach",
            "-t",
            "=claude",
        ]);
        child.shows([false]);
        // Times of clients are whole seconds, and one of the request's second counts as newer.
        thread::sleep(QUIET);
    }

    /// The session of each client with a terminal, in the order they attached.
    fn clients(&self) -> Vec<String> {
        self.tmux(&[
            "list-clients",
            "-f",
            "#{!:#{client_control_mode}}",
            "-F",
            "#{client_created} #{client_pid} #{session_id}",
        ])
        .lines()
        .map(|line| line.rsplit_once(' ').unwrap().1.to_string())
        .collect()
    }

    /// Waits until the clients are on Claude's session (`false`) or on a prompt with its question
    /// on screen (`true`), and returns the prompt's session.
    fn shows<const N: usize>(&self, on_prompt: [bool; N]) -> String {
        let mut prompt = String::new();
        let reached = wait_until(
            || {
                let clients = self.clients();

                prompt = clients
                    .iter()
                    .find(|session| *session != "$0")
                    .cloned()
                    .unwrap_or_default();

                clients.len() == N
                    && array::from_fn(|i| clients[i] != "$0") == on_prompt
                    && (prompt.is_empty()
                        || self
                            .tmux(&["capture-pane", "-p", "-t", &format!("{prompt}:")])
                            .contains("Allow"))
            },
            WAIT,
        );

        assert!(reached, "{on_prompt:?}: {:?}", self.clients());

        prompt
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.tmux(&["kill-server"]);

        let _ = fs::remove_dir_all(&self.dir);
    }
}

struct Terminal {
    script: Child,
    keys: ChildStdin,
}

impl Terminal {
    fn press(&mut self, keys: &[u8]) {
        match self.keys.write_all(keys) {
            Err(e) if e.kind() != io::ErrorKind::BrokenPipe => panic!("typing: {e}"),
            _ => {}
        }
    }

    fn press_until_answered<T>(&mut self, key: &[u8], request: &ScopedJoinHandle<T>) {
        assert!(wait_until(
            || {
                thread::sleep(QUIET);
                self.press(key);
                thread::sleep(Duration::from_millis(500));
                request.is_finished()
            },
            WAIT
        ));
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // A script that has already ended needs no kill.
        let _ = self.script.kill();
        let _ = self.script.wait();
    }
}

fn in_terminal(command: &mut Command, own: &Server, meta: &Server) {
    command
        .arg("--tmux")
        .arg("tmux")
        // The brokers of a meta session and its children share it, and so the locks in it.
        .env("XDG_RUNTIME_DIR", &meta.dir)
        .env("CLAUDE_JAIL_TMUX", "1")
        .env("TMUX", own.variable())
        .env("TMUX_PANE", "%0");
}

fn broker(own: &Server, meta: Option<&Server>) -> Broker {
    Broker::spawn(&bash(), |base, command| {
        in_terminal(command, own, meta.unwrap_or(own));

        if let Some(meta) = meta {
            let display = base.join("display");

            fs::write(&display, format!("{}\n%0\n", meta.variable())).unwrap();
            fs::set_permissions(&display, fs::Permissions::from_mode(0o600)).unwrap();
            command
                .env("CLAUDE_PROMPT_DISPLAY", &display)
                .env("CLAUDE_PROMPT_ORIGIN", "app");
        }
    })
}

fn assert_unanswered(b: &Broker) {
    assert!(b.zenity.prompts().is_empty());
    assert!(!b.root.join("marker").exists());
}

#[test]
fn enter_typed_while_attaching_does_not_answer_a_waiting_prompt() {
    let server = Server::start();
    let b = broker(&server, None);

    let _terminal = thread::scope(|s| {
        let request = s.spawn(|| b.host_run("touch marker"));

        thread::sleep(QUIET);
        assert!(!request.is_finished());

        let mut terminal = server.attach("=claude", b"\r\r");

        // Keys less than a second apart, across the switch to the prompt and after it.
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(200));
            terminal.press(b"\r");
        }

        server.shows([true]);
        assert!(!request.is_finished());
        assert_unanswered(&b);
        assert!(server.typed() > 0);

        terminal.press_until_answered(b"\r", &request);
        assert_eq!(request.join().unwrap(), run(0, "", ""));

        terminal
    });

    assert!(b.root.join("marker").exists());
    assert!(b.zenity.prompts().is_empty());
    server.shows([false]);
}

#[test]
fn the_longest_job_can_be_approved_on_50_rows() {
    let server = Server::start();
    let b = broker(&server, None);
    let [name, cmd, cwd, reason] = job::longest(&b);
    let mut terminal = server.attach("=claude", b"");

    server.shows([false]);
    thread::scope(|s| {
        let request =
            s.spawn(|| b.exchange(&job::job_line(job::start(&name, &cmd, &cwd, &reason))));

        server.shows([true]);
        terminal.press_until_answered(b"\r", &request);
        assert_eq!(
            request.join().unwrap(),
            reply(0, &format!("started {name}\n"), "")
        );
    });
    assert!(b.zenity.prompts().is_empty());
}

#[test]
fn a_prompt_goes_from_a_closed_terminal_to_the_next_one() {
    let server = Server::start();
    let b = broker(&server, None);
    let first = server.attach("=claude", b"");

    server.shows([false]);
    thread::scope(|s| {
        let request = s.spawn(|| b.host_run("touch marker"));

        server.shows([true]);
        drop(first);
        // Only Claude's session is left while nobody is attached.
        assert!(wait_until(
            || server.tmux(&["list-sessions", "-F", "#{session_id}"]) == "$0\n",
            WAIT
        ));
        assert!(!request.is_finished());

        let mut second = server.attach("=claude", b"");

        server.shows([true]);
        assert_unanswered(&b);
        second.press_until_answered(b"\x1b", &request);
        assert_eq!(request.join().unwrap(), run(125, "", DENIED));
    });

    assert_unanswered(&b);
}

#[test]
fn a_prompt_follows_the_user_to_a_second_terminal() {
    let server = Server::start();
    let b = broker(&server, None);
    let _control = server.control();
    let mut first = server.attach("=claude", b"");

    server.shows([false]);
    let _second = thread::scope(|s| {
        let request = s.spawn(|| b.host_run("touch marker"));

        server.shows([true]);

        let mut second = server.attach("=claude", b"");

        server.shows([false, true]);
        thread::sleep(QUIET);

        let typed = server.typed();

        first.press(b"\r");
        assert!(wait_until(|| server.typed() > typed, WAIT));
        thread::sleep(QUIET);
        server.shows([false, true]);
        assert!(!request.is_finished());

        second.press_until_answered(b"\r", &request);
        assert_eq!(request.join().unwrap(), run(0, "", ""));

        second
    });

    server.shows([false, false]);
    assert!(b.zenity.prompts().is_empty());
}

#[test]
fn enter_typed_while_attaching_to_the_prompt_session_does_not_answer() {
    let server = Server::start();
    let b = broker(&server, None);
    let _first = server.attach("=claude", b"");

    server.shows([false]);
    let _second = thread::scope(|s| {
        let request = s.spawn(|| b.host_run("touch marker"));
        let prompt = server.shows([true]);

        thread::sleep(QUIET);

        // The same size as the first terminal, so the prompt sees no resize and stays armed.
        let mut second = server.attach(&prompt, b"\r");

        server.shows([false, true]);
        assert!(!request.is_finished());
        assert_unanswered(&b);

        second.press_until_answered(b"\r", &request);
        assert_eq!(request.join().unwrap(), run(0, "", ""));

        second
    });

    server.shows([false, false]);
    assert!(b.zenity.prompts().is_empty());
}

#[test]
fn a_childs_prompt_goes_from_the_meta_session_to_the_childs_own_terminal() {
    let (own, meta) = (Server::start(), Server::start());
    let b = broker(&own, Some(&meta));

    thread::scope(|s| {
        let request = s.spawn(|| b.host_run("touch marker"));

        thread::sleep(QUIET);

        let _meta_terminal = meta.attach("=claude", b"");

        meta.shows([true]);

        let mut own_terminal = own.attach("=claude", b"");

        own.shows([true]);
        meta.shows([false]);
        assert!(!request.is_finished());

        own_terminal.press_until_answered(b"\r", &request);
        assert_eq!(request.join().unwrap(), run(0, "", ""));
    });

    assert!(b.root.join("marker").exists());
    assert!(b.zenity.prompts().is_empty());
}

#[test]
fn a_childs_prompt_does_not_arm_in_the_view_behind_another_prompt() {
    let (own, meta) = (Server::start(), Server::start());
    let (b, other) = (broker(&own, Some(&meta)), broker(&meta, None));
    let mut terminal = meta.attach("=claude", b"");

    meta.shows([false]);
    meta.view(&own);
    thread::scope(|s| {
        let mut covering = other
            .client("true")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();

        meta.shows([true]);

        let request = s.spawn(|| b.host_run("touch marker"));

        thread::sleep(QUIET * 2);
        own.shows([false]);
        covering.kill().unwrap();
        covering.wait().unwrap();
        meta.shows([false]);
        terminal.press(b"\r");
        own.shows([true]);
        assert!(!request.is_finished());
        assert_unanswered(&b);

        terminal.press_until_answered(b"\r", &request);
        assert_eq!(request.join().unwrap(), run(0, "", ""));
    });

    assert!(b.root.join("marker").exists());
}

#[test]
fn another_prompt_does_not_cover_a_childs_prompt_in_the_view() {
    let (own, meta) = (Server::start(), Server::start());
    let (b, other) = (broker(&own, Some(&meta)), broker(&meta, None));
    let mut terminal = meta.attach("=claude", b"");

    meta.shows([false]);
    meta.view(&own);
    thread::scope(|s| {
        let request = s.spawn(|| b.host_run("touch marker"));

        own.shows([true]);

        let second = s.spawn(|| other.host_run("touch marker"));

        thread::sleep(QUIET * 2);
        meta.shows([false]);
        // Pressed once, since a second Enter could reach the other prompt.
        terminal.press(b"\r");
        assert_eq!(request.join().unwrap(), run(0, "", ""));

        meta.shows([true]);
        terminal.press_until_answered(b"\x1b", &second);
        assert_eq!(second.join().unwrap(), run(125, "", DENIED));
    });

    assert!(b.root.join("marker").exists());
    assert_unanswered(&other);
}

#[test]
fn enter_typed_while_attaching_to_the_meta_session_does_not_answer_in_the_view() {
    let (own, meta) = (Server::start(), Server::start());
    let b = broker(&own, Some(&meta));
    // It must not hide the new terminal from the look at the clients.
    let _control = meta.control();
    let _first = meta.attach("=claude", b"");

    meta.shows([false]);
    meta.view(&own);
    thread::scope(|s| {
        let request = s.spawn(|| b.host_run("touch marker"));

        own.shows([true]);
        thread::sleep(QUIET);

        // The same size as the first terminal, so the prompt sees no resize and stays armed.
        let mut second = meta.attach("=claude", b"\r");

        meta.shows([false, true]);
        own.shows([false]);
        assert!(!request.is_finished());
        assert_unanswered(&b);

        second.press_until_answered(b"\r", &request);
        assert_eq!(request.join().unwrap(), run(0, "", ""));
    });

    assert!(b.root.join("marker").exists());
}

#[test]
fn a_childs_prompt_waits_for_a_meta_server_that_does_not_answer() {
    let (own, meta) = (Server::start(), Server::start());
    let b = broker(&own, Some(&meta));
    let mut terminal = own.attach("=claude", b"");
    let pid = meta.tmux(&["display-message", "-p", "#{pid}"]);
    let signal = |name| {
        let sent = Command::new(bash())
            .args(["-c", "kill \"$@\"", "kill", name, pid.trim()])
            .status();

        assert!(sent.unwrap().success());
    };

    own.shows([false]);
    signal("-STOP");
    thread::scope(|s| {
        let request = s.spawn(|| b.host_run("touch marker"));

        // Longer than a look at the server takes to fail.
        thread::sleep(Duration::from_secs(7));

        let clients = own.clients();

        // Before any assertion, since the end of the test asks the server to stop.
        signal("-CONT");
        assert_eq!(clients, ["$0"]);
        own.shows([true]);
        terminal.press_until_answered(b"\r", &request);
        assert_eq!(request.join().unwrap(), run(0, "", ""));
    });

    assert!(b.root.join("marker").exists());
    assert!(b.zenity.prompts().is_empty());
}

#[test]
fn a_childs_prompt_shows_on_its_own_terminal_once_the_meta_server_has_ended() {
    let (own, meta) = (Server::start(), Server::start());
    let b = broker(&own, Some(&meta));
    let mut terminal = own.attach("=claude", b"");

    own.shows([false]);
    meta.tmux(&["kill-server"]);
    thread::scope(|s| {
        let request = s.spawn(|| b.host_run("touch marker"));

        own.shows([true]);
        terminal.press_until_answered(b"\r", &request);
        assert_eq!(request.join().unwrap(), run(0, "", ""));
    });

    assert!(b.zenity.prompts().is_empty());
}

#[test]
fn the_password_typed_on_the_screen_unlocks_the_vault_of_a_command() {
    let server = Server::start();
    let mut got = PathBuf::new();
    let b = Broker::spawn(&bash(), |base, command| {
        got = base.join("got");
        install_executable(
            &base.join("unlock"),
            &format!(
                "#!{}\nread -r password\necho \"$password $CLAUDE_UNLOCK_STDIN\" >'{}'\n: >'{}'\n",
                bash().display(),
                got.display(),
                base.join("root/open").display()
            ),
        );
        with_unlock(base, command);
        in_terminal(command, &server, &server);
    });
    let mut terminal = server.attach("=claude", b"");
    let sees = |text: &str| {
        assert!(
            wait_until(
                || {
                    let prompt = server.clients().pop().unwrap_or_default();

                    server
                        .tmux(&["capture-pane", "-p", "-t", &format!("{prompt}:")])
                        .contains(text)
                },
                WAIT
            ),
            "{text}"
        );
    };

    server.shows([false]);
    thread::scope(|s| {
        let request = s.spawn(|| b.host_run(WAITS));

        sees("asks to run on the host");
        thread::sleep(QUIET);
        terminal.press(b"\r");
        sees(PHRASE);
        sees("which you approved:");
        thread::sleep(QUIET);
        terminal.press(b"\r");
        sees("Master password");
        thread::sleep(QUIET);
        terminal.press(b"made up\r");
        assert_eq!(request.join().unwrap(), run(0, "", ""));
    });

    server.shows([false]);
    assert_eq!(fs::read_to_string(got).unwrap(), "made up 1\n");
    assert_eq!(server.typed(), 0);
    assert!(b.zenity.prompts().is_empty());
}
