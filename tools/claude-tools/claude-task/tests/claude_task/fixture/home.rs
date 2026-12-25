use std::collections::BTreeMap;
use std::fs;
use std::fs::File;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use nix::fcntl::{Flock, FlockArg};
use serde_json::{Value, json};
use test_support::{WAIT, Zenity, bash, install_executable, tmpfs_dir, unique};

use crate::fixture::{
    CHILD_TMUX_CONF, CLAUDE_TASK, DONE, FAKE_SYSTEMCTL, FAKE_TMUX, INHERITED_TASK_ENV, PROMPT_ENV,
    TASK, TMUX_CONF, answered, changed,
};

const FAKE_CLAUDE: &str = r#"#!@bash@
for arg; do printf '%s\0' "$arg"; done > '@base@/claude-argv'
env -0 > '@base@/claude-env'
pwd -P > '@base@/claude-cwd'
umask > '@base@/claude-umask'
if [[ -e '@base@/task-set' ]]; then echo yes; else echo no; fi > '@base@/claude-task-set'
if [[ -S $CLAUDE_TASK_SOCK ]]; then echo yes; else echo no; fi > '@base@/claude-sock'
if [[ -e '@base@/claude-hold' ]]; then
  touch '@base@/claude-entered'
  while [[ ! -e '@base@/claude-release' ]]; do sleep 0.05; done
fi
"#;

const FAKE_SYSTEMD_CAT: &str = r#"#!@bash@
[[ -z ${LD_LIBRARY_PATH+set} ]] || printf '%s\n' "$0 $*" >> '@base@/ld.log'
printf '%s\0' "$@" > '@base@/cat-argv'
if [[ -e '@base@/task-set' ]]; then echo yes; else echo no; fi > '@base@/cat-task-set'
if [[ -e '@base@/cat-fail' ]]; then exit 1; fi
if [[ -e '@base@/cat-sleep' ]]; then printf '%s' $$ > '@base@/cat-pid'; exec sleep 30 > /dev/null 2>&1; fi
env -0 > '@base@/cat-env'
shift 2
exec "$@"
"#;

/// A fresh `HOME` and runtime directory for `start`, `child` and `attach`,
/// with fake tools and repositories beside them.
pub(crate) struct Home {
    pub(crate) base: PathBuf,
    pub(crate) short: PathBuf,
    pub(crate) home: PathBuf,
    pub(crate) run: PathBuf,
}

impl Home {
    pub(crate) fn new() -> Self {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(unique("claude-task-start"));

        for repo in [
            "projects/app",
            "projects/lib.rs",
            "projects/app/inner",
            "outside/app",
            "outside/stray",
        ] {
            fs::create_dir_all(base.join(repo).join(".git")).unwrap();
            fs::write(base.join(repo).join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        }
        fs::create_dir(base.join("bin")).unwrap();

        // The task socket lies below HOME, so HOME needs a short path.
        let short = fs::canonicalize(tmpfs_dir(&base)).unwrap();
        let base = fs::canonicalize(base).unwrap();
        let home = short.join("home");
        let run = short.join("run");

        fs::create_dir_all(home.join(".claude/handoffs/meta")).unwrap();
        fs::create_dir(&run).unwrap();

        for (name, script) in [
            ("claude", FAKE_CLAUDE),
            ("systemd-cat", FAKE_SYSTEMD_CAT),
            ("tmux", FAKE_TMUX),
            ("systemctl", FAKE_SYSTEMCTL),
        ] {
            let script = script
                .replace("@bash@", &bash().to_string_lossy())
                .replace("@base@", &short.to_string_lossy());

            install_executable(&base.join(name), &script);
        }
        Zenity::install(&base);

        let config = serde_json::json!({
            "claude": base.join("claude"),
            "tmux": base.join("tmux"),
            "tmuxConf": TMUX_CONF,
            "childTmuxConf": CHILD_TMUX_CONF,
            "promptMode": "terminal",
            "systemctl": base.join("systemctl"),
            "systemdCat": base.join("systemd-cat"),
            "zenity": base.join("zenity"),
            "taskLaunchBin": base.join("bin"),
            "projectsDir": base.join("projects"),
            "promptTimeout": 45,
            "startTimeout": 1,
            "launcherTimeout": WAIT,
        });

        fs::write(short.join("config.json"), config.to_string()).unwrap();

        let fx = Self {
            base,
            short,
            home,
            run,
        };

        fx.trust(&[("app", true), ("lib.rs", true)]);
        fx
    }

    pub(crate) fn repo(&self, path: &str) -> String {
        self.base.join(path).display().to_string()
    }

    /// `name` among the files the fake tools read and write, and the configuration.
    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.short.join(name)
    }

    pub(crate) fn root(&self) -> PathBuf {
        self.home.join(".local/state/claude-task")
    }

    pub(crate) fn handoffs(&self) -> PathBuf {
        self.home.join(".claude/handoffs/meta")
    }

    /// Writes `~/.claude.json` with the folder-trust flag of each project repository.
    pub(crate) fn trust(&self, flags: &[(&str, bool)]) {
        let projects: serde_json::Map<String, serde_json::Value> = flags
            .iter()
            .map(|(name, flag)| {
                (
                    self.repo(&format!("projects/{name}")),
                    serde_json::json!({ "hasTrustDialogAccepted": flag }),
                )
            })
            .collect();
        let state = serde_json::json!({ "numStartups": 3, "projects": projects });

        fs::write(self.home.join(".claude.json"), state.to_string()).unwrap();
    }

    pub(crate) fn command(&self, subcommand: &str) -> Command {
        let mut command = Command::new(CLAUDE_TASK);

        command
            .arg(subcommand)
            .env("HOME", &self.home)
            .env("XDG_RUNTIME_DIR", &self.run)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        for name in PROMPT_ENV {
            command.env_remove(name);
        }

        command
    }

    pub(crate) fn start_command(&self, args: &[&str]) -> Command {
        let mut command = self.command("start");

        command
            .arg(self.file("config.json"))
            .args(args)
            .stdin(Stdio::piped());

        command
    }

    pub(crate) fn list_tasks(&self, args: &[&str]) -> Output {
        self.start_command(&[&["--list"], args].concat())
            .env("TZ", "UTC")
            .output()
            .unwrap()
    }

    pub(crate) fn out_status(&self, id: &str, session: &str, content: &str, modified: SystemTime) {
        let dir = self.root().join(format!("{id}.out/{session}"));

        fs::create_dir_all(&dir).unwrap();

        let mut file = File::create(dir.join("status.md")).unwrap();

        file.write_all(content.as_bytes()).unwrap();
        file.set_modified(modified).unwrap();
    }

    /// Creates the task directory `id` and its state directory in the task root.
    pub(crate) fn task(&self, id: &str) {
        for dir in [id.to_owned(), format!("{id}.state")] {
            fs::create_dir_all(self.root().join(dir)).unwrap();
        }
    }

    /// Holds the launcher's lock of task `id`, as a running launcher does.
    pub(crate) fn launcher(&self, id: &str) -> Flock<File> {
        let lock = File::create(self.root().join(format!("{id}.state/lock"))).unwrap();

        Flock::lock(lock, FlockArg::LockExclusiveNonblock).unwrap()
    }

    /// Makes the fake tmux list `sessions` on task `id`'s socket and writes a launch record
    /// for each of `records`; returns the socket.
    pub(crate) fn sessions(&self, id: &str, sessions: &[&str], records: &[&str]) -> String {
        let dir = self.run.join("claude-task").join(id);
        let sock = dir.join("tmux.sock");

        fs::create_dir_all(&dir).unwrap();
        fs::write(&sock, "").unwrap();
        fs::write(
            dir.join("tmux.sock.sessions"),
            sessions
                .iter()
                .map(|name| format!("{name}\n"))
                .collect::<String>(),
        )
        .unwrap();

        for slug in records {
            fs::write(dir.join(format!("{slug}.json")), "{}\n").unwrap();
        }

        sock.display().to_string()
    }

    /// Leaves a tmux socket of task `id` whose fake server answers as `kind` says: `gone`
    /// fails, `hang` never answers; returns the socket.
    pub(crate) fn server(&self, id: &str, kind: &str) -> String {
        let dir = self.run.join("claude-task").join(id);

        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("tmux.sock"), "").unwrap();
        fs::write(dir.join(format!("tmux.sock.{kind}")), "").unwrap();

        dir.join("tmux.sock").display().to_string()
    }

    /// Creates task `id` finished, with a done package in session `app`, a report and a lock
    /// file no launcher holds.
    pub(crate) fn finished_task(&self, id: &str) {
        self.task(id);
        self.out_status(id, "app", DONE, changed());
        fs::write(self.root().join(id).join("report.md"), "# report\n").unwrap();
        File::create(self.root().join(format!("{id}.state/lock"))).unwrap();
    }

    pub(crate) fn clear_tasks(&self, answer: &str) -> Output {
        self.start(&["--clear"], answer)
    }

    pub(crate) fn start(&self, args: &[&str], answer: &str) -> Output {
        answered(&mut self.start_command(args), answer)
            .wait_with_output()
            .unwrap()
    }

    pub(crate) fn list(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.file(name))
            .unwrap()
            .split_terminator('\0')
            .map(String::from)
            .collect()
    }

    pub(crate) fn read(&self, name: &str) -> String {
        fs::read_to_string(self.file(name)).unwrap()
    }

    pub(crate) fn claude_env(&self) -> BTreeMap<String, String> {
        self.list("claude-env")
            .iter()
            .filter_map(|entry| entry.split_once('='))
            .map(|(name, value)| (name.into(), value.into()))
            .collect()
    }

    pub(crate) fn claude_ran(&self) -> bool {
        self.file("claude-argv").exists()
    }

    pub(crate) fn record(&self, name: &str, record: &serde_json::Value) -> PathBuf {
        let dir = self.run.join("claude-task").join(TASK);
        let path = dir.join(name);

        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(&path, record.to_string()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

        path
    }

    pub(crate) fn child_command(&self, record: &Path) -> Command {
        let mut command = Command::new(bash());

        // The launcher's umask reaches a child through tmux.
        command
            .args(["-c", "umask 077; exec \"$0\" \"$@\"", CLAUDE_TASK, "child"])
            .arg(record)
            .envs(INHERITED_TASK_ENV)
            .env("PWD", "/")
            .current_dir("/");

        command
    }

    pub(crate) fn child(&self, record: &Path) -> Output {
        self.child_command(record).output().unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        for dir in [&self.base, &self.short] {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

/// Checks that the meta session was started with `--name <title>`, the settings of its title
/// hook and then `prompt`.
pub(crate) fn assert_meta_argv(fx: &Home, title: &str, prompt: &[String]) {
    let argv = fx.list("claude-argv");
    let settings = json!({ "hooks": { "UserPromptSubmit": [{ "hooks": [
        { "type": "command", "command": "task-status --title", "timeout": 5 }
    ] }] } });

    assert_eq!(argv.len(), 4 + prompt.len(), "{argv:?}");
    assert_eq!(argv[..3], ["--name", title, "--settings"]);
    assert_eq!(serde_json::from_str::<Value>(&argv[3]).unwrap(), settings);
    assert_eq!(argv[4..], *prompt);
}
