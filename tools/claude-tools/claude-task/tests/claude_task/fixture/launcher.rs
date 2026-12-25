use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};
use std::{fs, process};

use nix::fcntl::{Flock, FlockArg};
use serde_json::Value;
use test_support::{
    Log, Served, WAIT, Zenity, bash, install_executable, tmpfs_dir, unique, wait_until,
};

use crate::fixture::{
    CHILD_BINARY, CHILD_TMUX_CONF, CLAUDE_LAUNCHER, CLAUDE_TASK, FAKE_SYSTEMCTL, FAKE_TMUX,
    GENERATED, INHERITED_SETTINGS, PROMPT_ENV, TASK, TASK_LAUNCH, TASK_STATUS, accepts,
    session_unit, tmux_calls,
};

pub(crate) struct Fixture {
    pub(crate) base: PathBuf,
    pub(crate) short: PathBuf,
    pub(crate) root: PathBuf,
    pub(crate) run: PathBuf,
    pub(crate) zenity: Zenity,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(unique("claude-task"));

        for repo in [
            "projects/app",
            "projects/lib.rs",
            "projects/spare",
            "outside/stray",
        ] {
            fs::create_dir_all(base.join(repo).join(".git")).unwrap();
            fs::write(base.join(repo).join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        }

        let short = fs::canonicalize(tmpfs_dir(&base)).unwrap();
        let base = fs::canonicalize(base).unwrap();
        let root = short.join("root");

        for slug in ["app", "lib_rs", "spare", "stray"] {
            let dir = root.join(TASK).join("repos").join(slug);

            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("brief-1.md"), "# brief\n").unwrap();
        }

        for dir in [".state", ".out"] {
            fs::create_dir(root.join(format!("{TASK}{dir}"))).unwrap();
        }

        // The meta session's Claude pane, with no view window.
        fs::write(short.join("panes"), "0 0 40 100\n").unwrap();

        for (name, script) in [("tmux", FAKE_TMUX), ("systemctl", FAKE_SYSTEMCTL)] {
            let script = script
                .replace("@bash@", &bash().to_string_lossy())
                .replace("@base@", &short.to_string_lossy());

            install_executable(&base.join(name), &script);
        }

        Self {
            zenity: Zenity::install(&base),
            run: short.join("run"),
            base,
            short,
            root,
        }
    }

    pub(crate) fn command(&self, parent: u32, task: &str, repos: &[String]) -> Command {
        let mut command = Command::new(CLAUDE_TASK);

        command
            .arg("serve")
            .arg("--zenity")
            .arg(self.zenity.path())
            .args(["--prompt-timeout", "45"])
            .arg("--tmux")
            .arg(self.base.join("tmux"))
            .args(["--child-tmux-conf", CHILD_TMUX_CONF])
            .arg("--systemctl")
            .arg(self.base.join("systemctl"))
            .args(["--claude", CLAUDE_LAUNCHER, "--claude-task", CHILD_BINARY])
            .arg("--projects-dir")
            .arg(self.base.join("projects"))
            .arg("--task-root")
            .arg(&self.root)
            .arg("--runtime-dir")
            .arg(&self.run)
            .args([
                "--start-timeout",
                "1",
                "--parent",
                &parent.to_string(),
                task,
            ])
            .args(repos)
            .env("DISPLAY", ":test")
            .env("HOME", self.base.join("home"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        for name in PROMPT_ENV.iter().chain(&INHERITED_SETTINGS) {
            command.env_remove(name);
        }

        command
    }

    pub(crate) fn repo(&self, path: &str) -> String {
        self.base.join(path).display().to_string()
    }

    /// Creates the task `GENERATED` with the member `app` and returns its launcher's command.
    pub(crate) fn generated(&self) -> Command {
        let dir = self.root.join(GENERATED).join("repos/app");

        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("brief-1.md"), "# brief\n").unwrap();

        for dir in [".state", ".out"] {
            fs::create_dir(self.root.join(format!("{GENERATED}{dir}"))).unwrap();
        }

        self.command(process::id(), GENERATED, &[self.repo("projects/app")])
    }
}

pub(crate) struct Launcher {
    pub(crate) fx: Fixture,
    pub(crate) sock: PathBuf,
    pub(crate) log: Log,
    pub(crate) server: Served,
}

impl Launcher {
    pub(crate) fn start() -> Self {
        Self::spawn(&["projects/app", "projects/lib.rs"])
    }

    pub(crate) fn spawn(repos: &[&str]) -> Self {
        Self::serve(Fixture::new(), repos)
    }

    /// Starts a launcher on a prepared fixture; without repositories it serves a discovery task.
    pub(crate) fn serve(fx: Fixture, repos: &[&str]) -> Self {
        let repos: Vec<String> = repos.iter().map(|repo| fx.repo(repo)).collect();
        let command = fx.command(process::id(), TASK, &repos);

        Self::run(fx, command, TASK)
    }

    pub(crate) fn generated(fx: Fixture) -> Self {
        let command = fx.generated();

        Self::run(fx, command, GENERATED)
    }

    pub(crate) fn run(fx: Fixture, mut command: Command, task: &str) -> Self {
        let mut server = command.spawn().unwrap();
        let log = Log::capture(&mut server);
        let sock = fx.root.join(format!("{task}.sock"));

        assert!(accepts(&sock), "the launcher did not start");
        let dirs = [fx.base.clone(), fx.short.clone()];

        Self {
            fx,
            sock,
            log,
            server: Served::new(server, dirs),
        }
    }

    pub(crate) fn repo(&self, name: &str) -> String {
        self.fx.repo(&format!("projects/{name}"))
    }

    /// `name` among the files the fake tmux and systemctl read and write.
    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.fx.short.join(name)
    }

    pub(crate) fn exchange(&self, raw: &[u8]) -> String {
        let mut conn = UnixStream::connect(&self.sock).unwrap();
        let mut line = String::new();

        conn.write_all(raw).unwrap();
        BufReader::new(conn).read_line(&mut line).unwrap();

        line
    }

    pub(crate) fn task_launch(&self, request: &str) -> (i32, String, String) {
        let output = Command::new(TASK_LAUNCH)
            .arg(request)
            .env("CLAUDE_TASK_SOCK", &self.sock)
            .output()
            .unwrap();

        (
            output.status.code().unwrap(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    /// Makes the fake tmux bring up a jail unit that binds `repo` and the out directory of
    /// `session`, as a child's jail does, when it starts `session`.
    pub(crate) fn jail_appears(&self, repo: &str, session: &str) {
        fs::write(
            self.file(&format!("units.{session}")),
            session_unit(repo, &self.out(session)),
        )
        .unwrap();
    }

    /// The out directory of `session`.
    pub(crate) fn out(&self, session: &str) -> String {
        self.sock
            .with_extension("out")
            .join(session)
            .display()
            .to_string()
    }

    /// Writes the brief `name` of `session` and returns its path.
    pub(crate) fn add_brief(&self, session: &str, name: &str) -> String {
        let dir = self.sock.with_extension("").join("repos").join(session);

        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(name), "# brief\n").unwrap();
        dir.join(name).display().to_string()
    }

    pub(crate) fn tmux_calls(&self) -> Vec<Vec<String>> {
        tmux_calls(&self.fx.short)
    }

    /// The calls that asked the fake systemctl for the states of jobs.
    pub(crate) fn states_calls(&self) -> Vec<String> {
        fs::read_to_string(self.file("states-argv"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    pub(crate) fn used(&self) -> Option<String> {
        fs::read_to_string(self.fx.root.join(format!("{TASK}.state/used"))).ok()
    }

    pub(crate) fn members(&self) -> Option<String> {
        fs::read_to_string(self.fx.root.join(format!("{TASK}.state/repos"))).ok()
    }

    pub(crate) fn brief(&self, slug: &str, name: &str) -> String {
        format!("{}/{TASK}/repos/{slug}/{name}", self.fx.root.display())
    }

    /// The path of the child's `status.md`, with its out directory created.
    pub(crate) fn status_file(&self, slug: &str) -> PathBuf {
        let dir = self.fx.root.join(format!("{TASK}.out/{slug}"));

        fs::create_dir_all(&dir).unwrap();
        dir.join("status.md")
    }

    /// Writes the child's `status.md`, last changed 100 seconds ago.
    pub(crate) fn write_status(&self, slug: &str, content: &[u8]) {
        let path = self.status_file(slug);

        fs::write(&path, content).unwrap();
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(100))
            .unwrap();
    }

    /// Sends a status request and returns the rows of its reply, failing rather than
    /// hanging when no reply comes.
    pub(crate) fn status(&self) -> Vec<Value> {
        let mut conn = UnixStream::connect(&self.sock).unwrap();
        let mut line = String::new();

        conn.set_read_timeout(Some(Duration::from_secs(WAIT)))
            .unwrap();
        conn.write_all(b"{\"status\":{}}\n").unwrap();
        BufReader::new(conn).read_line(&mut line).unwrap();

        assert!(
            line.starts_with("{\"status\":[") && line.ends_with("}\n"),
            "{line}"
        );
        assert!(
            line.trim_end().bytes().all(|b| (b' '..=b'~').contains(&b)),
            "{line}"
        );

        let reply: Value = serde_json::from_str(&line).unwrap();

        reply["status"].as_array().unwrap().clone()
    }

    pub(crate) fn task_status(&self) -> (i32, String, String) {
        let output = Command::new(TASK_STATUS)
            .env("CLAUDE_TASK_SOCK", &self.sock)
            .output()
            .unwrap();

        (
            output.status.code().unwrap(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    /// Starts a launcher in the meta session's private tmux, so its draw thread runs.
    pub(crate) fn meta(repos: &[&str]) -> Self {
        let fx = Fixture::new();
        let repos: Vec<String> = repos.iter().map(|repo| fx.repo(repo)).collect();
        let mut command = fx.command(process::id(), TASK, &repos);

        command
            .env("XDG_RUNTIME_DIR", &fx.short)
            .env("TMUX", "/run/tmux.sock,4242,0")
            .env("TMUX_PANE", "%7")
            .env("CLAUDE_JAIL_TMUX", "1");

        Self::run(fx, command, TASK)
    }

    /// `name` in the task directory.
    pub(crate) fn task_file(&self, name: &str) -> PathBuf {
        self.fx.root.join(TASK).join(name)
    }

    /// The panel's text as last drawn, failing unless it holds only printable ASCII and newlines.
    pub(crate) fn panel(&self) -> String {
        let text = fs::read(self.fx.run.join(TASK).join("panel")).unwrap_or_default();

        assert!(
            text.iter()
                .all(|&b| b == b'\n' || (b' '..=b'~').contains(&b)),
            "{}",
            String::from_utf8_lossy(&text)
        );
        String::from_utf8(text).unwrap()
    }

    pub(crate) fn shows_panel(&self, text: &str) -> bool {
        wait_until(|| self.panel() == text, WAIT)
    }
}

pub(crate) fn hold_prompt(l: &Launcher, session: &str) -> Flock<File> {
    Flock::lock(
        File::create(l.fx.run.join(TASK).join(format!("{session}.prompt.lock"))).unwrap(),
        FlockArg::LockExclusiveNonblock,
    )
    .unwrap()
}

/// Starts a discovery launcher whose home has an empty `~/.claude.json`.
pub(crate) fn discovery_with_claude_json() -> Launcher {
    let fx = Fixture::new();
    let home = fx.base.join("home");

    fs::create_dir(&home).unwrap();
    fs::write(home.join(".claude.json"), r#"{"projects":{}}"#).unwrap();

    Launcher::serve(fx, &[])
}

pub(crate) fn trusted(l: &Launcher, path: &str) -> bool {
    let state: serde_json::Value =
        serde_json::from_slice(&fs::read(l.fx.base.join("home/.claude.json")).unwrap()).unwrap();

    state["projects"][path]["hasTrustDialogAccepted"] == true
}
