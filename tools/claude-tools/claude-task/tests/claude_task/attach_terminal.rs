//! `attach` on a terminal with real tmux servers.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use test_support::{WAIT, bash, wait_until};

use crate::fixture::{CLAUDE_TASK, Home, TASK, text, wait_child};

const F8: &[u8] = b"\x1b[19~";
const QUESTION: &str = "Number, or q to quit: ";

/// A real tmux server that ends with the test.
pub(crate) struct Server(PathBuf);

impl Server {
    pub(crate) fn start(socket: PathBuf, args: &[&str]) -> Self {
        let server = Self(socket);

        fs::create_dir_all(server.0.parent().unwrap()).unwrap();
        server.tmux(
            &[
                &["-f", "/dev/null", "new-session", "-d"],
                args,
                &[
                    ";",
                    "bind-key",
                    "-T",
                    "root",
                    "F8",
                    "detach-client",
                    ";",
                    "set-option",
                    "-s",
                    "escape-time",
                    "0",
                ],
            ]
            .concat(),
        );

        server
    }

    pub(crate) fn tmux(&self, args: &[&str]) -> String {
        let output = Command::new("tmux")
            .args(["-u", "-S"])
            .arg(&self.0)
            .args(args)
            .env_remove("TMUX")
            .output()
            .unwrap();

        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout).into()
    }

    /// Waits until a pane of this server has a title that contains `title`.
    fn is_titled(&self, title: &str) -> bool {
        wait_until(
            || {
                self.tmux(&["list-panes", "-a", "-F", "#{pane_title}"])
                    .contains(title)
            },
            WAIT,
        )
    }

    fn runs(&self) -> bool {
        Command::new("tmux")
            .arg("-NS")
            .arg(&self.0)
            .arg("list-sessions")
            .output()
            .unwrap()
            .status
            .success()
    }

    /// Waits until the clients of this server are on `sessions`.
    fn has_clients(&self, sessions: &str) -> bool {
        wait_until(
            || self.tmux(&["list-clients", "-F", "#{session_id}"]).trim() == sessions,
            WAIT,
        )
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = Command::new("tmux")
            .arg("-S")
            .arg(&self.0)
            .arg("kill-server")
            .stderr(Stdio::null())
            .status();
    }
}

pub(crate) struct Terminal {
    pub(crate) script: Child,
    log: PathBuf,
}

impl Terminal {
    /// Runs `attach` with `word`, or without one when it is empty.
    pub(crate) fn attach(fx: &Home, word: &str) -> Self {
        Self::attach_before(fx, word, "true")
    }

    /// Runs `attach` with `words` and then the shell command `next` on the same terminal.
    fn attach_before(fx: &Home, words: &str, next: &str) -> Self {
        let log = fx.file("terminal");
        let script = fx
            .command("attach")
            .get_envs()
            .fold(
                &mut Command::new("script"),
                |command, (name, value)| match value {
                    Some(value) => command.env(name, value),
                    None => command.env_remove(name),
                },
            )
            .arg("-qfec")
            .arg(format!(
                "stty cols 60 rows 30; '{CLAUDE_TASK}' attach '{}' {words} && {next}",
                fx.file("config.json").display()
            ))
            .arg("/dev/null")
            .env("TERM", "xterm-256color")
            .env("SHELL", bash())
            .env("TMUX", "/nowhere,1,0")
            .stdin(Stdio::piped())
            .stdout(File::create(&log).unwrap())
            .spawn()
            .unwrap();

        Self { script, log }
    }

    pub(crate) fn press(&mut self, keys: &[u8]) {
        self.script.stdin.as_mut().unwrap().write_all(keys).unwrap();
    }

    fn shown(&self) -> String {
        String::from_utf8_lossy(&fs::read(&self.log).unwrap()).replace("\r\n", "\n")
    }

    /// Waits until `text` was shown.
    pub(crate) fn shows(&self, text: &str) {
        assert!(
            wait_until(|| self.shown().contains(text), WAIT),
            "{text:?}: {:?}",
            self.shown()
        );
    }

    /// What was shown since the question before, once it is asked for the `count`th time.
    pub(crate) fn asked(&self, count: usize) -> String {
        assert!(
            wait_until(|| self.shown().matches(QUESTION).count() >= count, WAIT),
            "{}",
            self.shown()
        );
        self.shown().split(QUESTION).nth(count - 1).unwrap().into()
    }
}

fn title(title: &str) -> [String; 5] {
    [
        "--".into(),
        bash().display().to_string(),
        "-c".into(),
        "printf '\\033]2;%s\\007' \"$0\"; exec sleep 1000".into(),
        title.into(),
    ]
}

fn own_server(fx: &Home, pid: u32, repo: &Path, shown: &str, name: Option<&str>) -> Server {
    let command = title(shown);
    let mut args = vec!["-c", repo.to_str().unwrap()];

    args.extend(command.iter().map(String::as_str));

    if let Some(name) = name {
        args.extend([";", "set-option", "-F", "@claude-pane", "#{pane_id}"]);
        args.extend([";", "set-option", "@claude-name", name]);
    }

    Server::start(fx.run.join(format!("claude-tmux/{pid}.sock")), &args)
}

fn real_tmux() -> Home {
    let fx = Home::new();
    let mut config: Value = serde_json::from_str(&fx.read("config.json")).unwrap();

    config["tmux"] = json!("tmux");
    fs::write(fx.file("config.json"), config.to_string()).unwrap();

    fx
}

#[test]
fn a_long_title_hides_no_other_session() {
    let fx = real_tmux();
    let socket = PathBuf::from(fx.sessions(TASK, &[], &["app", "web"]));
    // More than is read of a server's answer.
    let long = "printf '\\033]2;Build%070000d\\007' 0; exec sleep 1000";
    let shell = bash().display().to_string();
    let child = Server::start(socket, &["-s", "app", "--", &shell, "-c", long]);
    let web = title("Serve");

    child.tmux(
        &[
            &["new-session", "-d", "-s", "web"],
            &web.each_ref().map(String::as_str)[..],
        ]
        .concat(),
    );
    assert!(child.is_titled("Build0") && child.is_titled("Serve"));

    let output = fx
        .command("attach")
        .arg(fx.file("config.json"))
        .output()
        .unwrap();
    let shown = text(&output.stdout);

    assert!(
        shown.contains(&format!("\n»   Build{:043}\n  2 web  ", 0)),
        "{shown}"
    );
    assert!(shown.ends_with("\n»   Serve\n"), "{shown}");
}

#[test]
fn a_session_left_with_f8_returns_to_the_refreshed_list() {
    let fx = real_tmux();

    // The second server is one from before the pane was marked and the session named.
    let app = own_server(
        &fx,
        41,
        &fx.base.join("projects/app"),
        &format!("\u{2733} P $0 %0 1 x{}", "\u{301}#[x]".repeat(100)),
        Some("-a \"b\" 'c'; #{pid} #(id)\n,}"),
    );
    let lib = own_server(&fx, 42, &fx.base.join("projects/lib.rs"), "Lint", None);
    let child = Server::start(
        PathBuf::from(fx.sessions(TASK, &[], &["app+api"])),
        &[
            &["-s", "app+api"],
            &title("Build").each_ref().map(String::as_str)[..],
        ]
        .concat(),
    );

    child.tmux(&["new-session", "-d", "--", "sleep", "1000"]);
    app.tmux(&["split-window", "-d", "--", "sleep", "1000"]);
    app.tmux(&["new-session", "-d", "--", "sleep", "1000"]);

    assert!(app.is_titled("%0 1 x") && lib.is_titled("Lint") && child.is_titled("Build"));

    let mut terminal = Terminal::attach(&fx, "");
    // The state depends on how long this test took so far.
    let names = |list: &str| -> Vec<String> {
        list.lines()
            .map(|line| match line.split_once("  ") {
                Some((name, rest)) if !name.is_empty() && name != "»" => {
                    format!("{name} {}", rest.split("  ").last().unwrap())
                }
                _ => line.into(),
            })
            .collect()
    };
    let rows = [
        "1 -a \"b\" 'c'; #{pid} #(id)?,} detached",
        "» ??? P $0 %0 1 x??#[x]??#[x]??#[x]??#[x]??#[x]??#",
        "2 lib.rs detached",
        "» Lint",
        "task demo",
        "  3 app+api  working  detached",
        "»   Build",
    ];
    let first = names(&terminal.asked(1));

    assert_eq!(first[..5], rows[..5], "{first:?}");
    assert!(first[5].starts_with("  3 app+api  ") && first[5].ends_with("  detached"));
    assert_eq!(first[6..], rows[6..], "{first:?}");

    for (count, choice, server) in [(2, "1\n", &app), (3, "2\n", &lib), (4, "3\n", &child)] {
        terminal.press(choice.as_bytes());
        assert!(server.has_clients("$0"));
        terminal.press(F8);
        assert!(server.has_clients(""));

        let shown = terminal.asked(count);

        assert!(shown.contains("\n1 -a "), "{shown}");
        assert!(shown.contains("\n  3 app+api  "), "{shown}");
    }

    lib.tmux(&["kill-server"]);
    terminal.press(b"2\n");

    let shown = names(&terminal.asked(5));

    assert!(
        shown.contains(&"lib.rs: the session has ended or does not answer.".to_owned()),
        "{shown:?}"
    );
    assert!(shown.iter().any(|row| row.starts_with("  2 app+api  ")));
    terminal.press(b"q\n");
    assert!(wait_child(&mut terminal.script).success());
}

#[test]
fn a_paste_beyond_the_end_of_a_session_reaches_neither_the_list_nor_the_shell() {
    // By the list, by the only hit, and by a child session's slug.
    for (words, picks) in [("", true), ("app", false), (&*format!("{TASK} web"), false)] {
        let fx = real_tmux();
        let pasted = fx.file("pasted");
        let ends = "stty raw -echo; printf '\\033]2;Ready\\007'; read -rN 1";
        let shell = bash().display().to_string();
        let ending = Server::start(
            fx.run.join("claude-tmux/41.sock"),
            &[
                "-s",
                "app",
                "--",
                &shell,
                "-c",
                ends,
                ";",
                "set-option",
                "@claude-name",
                "app",
            ],
        );
        let staying = Server::start(
            PathBuf::from(fx.sessions(TASK, &[], &["web"])),
            &["-s", "web", "--", &shell, "-c", ends],
        );
        let (ending, other) = if words.contains(' ') {
            (staying, ending)
        } else {
            (ending, staying)
        };

        assert!(ending.is_titled("Ready") && other.is_titled("Ready"));

        let mut terminal =
            Terminal::attach_before(&fx, words, &format!("exec cat >'{}'", pasted.display()));

        if picks {
            terminal.asked(1);
            terminal.press(b"1\n");
        }
        assert!(ending.has_clients("$0"));

        let mut ended = None;

        while ended.is_none_or(|ended: Instant| ended.elapsed() < Duration::from_millis(700)) {
            terminal.press(b"echo pasted\n\n");
            thread::sleep(Duration::from_millis(5));

            if ended.is_none() && !ending.runs() {
                ended = Some(Instant::now());
            }
        }

        if picks {
            let shown = terminal.asked(2);

            assert!(shown.contains("app: the session has ended"), "{shown}");
            terminal.press(b"q\n");
        }
        assert!(wait_until(|| pasted.exists(), WAIT), "{words:?}");
        drop(terminal.script.stdin.take());
        assert!(wait_child(&mut terminal.script).success());
        assert_eq!(fs::read_to_string(&pasted).unwrap(), "", "{words:?}");
    }
}
