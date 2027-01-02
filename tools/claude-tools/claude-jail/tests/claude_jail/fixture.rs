use nix::fcntl::{FcntlArg, OFlag, fcntl, open};
use nix::libc;
use nix::mount::{MsFlags, mount};
use nix::pty::openpty;
use nix::sched::{CloneFlags, unshare};
use nix::sys::signal::{Signal, kill};
use nix::sys::stat::Mode;
use nix::unistd::{Pid, getegid, geteuid, write};
use std::ffi::{CStr, CString, OsString};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, symlink};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::OnceLock;
use test_support::{WAIT, unique};

pub(crate) const CLAUDE_JAIL: &str = env!("CARGO_BIN_EXE_claude-jail");

// Cargo sets CARGO_BIN_EXE_* only for the crate's own bins; the sibling crates'
// bins land in the same target directory under a workspace build.
pub(crate) fn sibling(name: &str) -> String {
    let path = Path::new(CLAUDE_JAIL).with_file_name(name);
    assert!(
        path.is_file(),
        "{} missing; run cargo test --workspace",
        path.display()
    );
    path.to_str().unwrap().to_owned()
}

const FAKE_SYSTEMCTL: &str = r#"#!/bin/sh
echo "$*" >> '@base@/systemctl.log'
[ -z "${LD_LIBRARY_PATH+set}" ] || echo "$*" >> '@base@/ld.log'
case "$*" in
  "is-active --quiet "*) [ ! -e "@base@/down-$3" ] ;;
  "--user start claude-gateway") [ ! -e '@base@/down-start' ] ;;
  "--user show -P MainPID "*) cat '@base@/main.pid' 2>/dev/null || echo 0 ;;
  "--user show -P ActiveState "*)
    case "$5" in $(cat '@base@/active-units' 2>/dev/null)) echo active ;; *) echo inactive ;; esac
    [ ! -e '@base@/down-show' ] ;;
  "--user show --timestamp=unix claude-job-"*) cat '@base@/states' ;;
esac
"#;
const FAKE_SYSTEMD_CAT: &str = r#"#!/bin/sh
echo "$$ $*" >> '@base@/cat.log'
[ -z "${LD_LIBRARY_PATH+set}" ] || echo "$*" >> '@base@/ld.log'
printf '%s\n' "${TMUX-}" "${TMUX_PANE-}" "${CLAUDE_JAIL_TMUX-}" "${CLAUDE_JAIL_ARGS-unset}" \
  > '@base@/cat.env'
shift 2
exec "$@"
"#;
const FAKE_SYSTEMD_RUN: &str = r#"#!/bin/sh
printf '%s\n' "$@" > '@base@/run.argv'
cp "$XDG_RUNTIME_DIR"/claude-session/* '@base@/'
[ -z "${LD_LIBRARY_PATH+set}" ] || echo "$*" >> '@base@/ld.log'
if [ -e '@base@/hang' ]; then
  echo $$ > '@base@/run.pid'
  exec sleep 600
fi
exit 7
"#;

pub(crate) const FAKE_UNUSED: &str = "#!/bin/sh\nexit 1\n";
pub(crate) const NOT_A_REPOSITORY: &str =
    "Warning: Not in a git repository; assuming current directory\n";
pub(crate) const TASK_INPUTS: [&str; 10] = [
    "CLAUDE_TASK_ROLE",
    "CLAUDE_TASK_DIR",
    "CLAUDE_TASK_OUT",
    "CLAUDE_TASK_SOCK",
    "CLAUDE_TASK_ADD_DIRS",
    "CLAUDE_TASK_PROJECTS",
    "CLAUDE_HANDOFF_DIR",
    "CLAUDE_HANDOFF_FILE",
    "CLAUDE_BIND_RO",
    "CLAUDE_BIND_RW",
];
pub(crate) const UNSET_ENV: [&str; 7] = [
    "TMUX",
    "TMUX_PANE",
    "CLAUDE_JAIL_TMUX",
    "CLAUDE_JAIL_DIR",
    "CLAUDE_JAIL_ARGS",
    "CLAUDE_PROMPT_DISPLAY",
    "CLAUDE_PROMPT_ORIGIN",
];
pub(crate) const READ_ONLY_TAIL: &str = "/run/current-system /run/wrappers -/run/opengl-driver \
                              -/run/claude-docker /store/resolve:/run/systemd/resolve \
                              /store/ssh_config:/etc/ssh/ssh_config";

/// The launcher configuration, with its fake programs written below `base`.
fn launch_config(base: &Path, home: &Path, tmux: &test_support::Tmux) -> serde_json::Value {
    serde_json::json!({
        "pasta": fake(base, "pasta", FAKE_UNUSED),
        "socat": fake(base, "socat", FAKE_UNUSED),
        "nsenter": fake(base, "nsenter", FAKE_UNUSED),
        "forwardTcp": "29000-29999",
        "dnsForward": "169.254.1.1",
        "systemctl": fake(base, "systemctl", FAKE_SYSTEMCTL),
        "systemdRun": fake(base, "systemd-run", FAKE_SYSTEMD_RUN),
        "systemdCat": fake(base, "systemd-cat", FAKE_SYSTEMD_CAT),
        "setsid": fake(base, "setsid", FAKE_UNUSED),
        "resolveDir": "/store/resolve",
        "sshConfig": "/store/ssh_config",
        "knownHosts": base.join("known_hosts"),
        "claude": "/store/claude",
        "waitForRoute": "/store/wait-for-route",
        "hostRunBin": "/store/host-run/bin",
        "pythonBin": "/store/python/bin",
        "zenity": fake(base, "zenity", FAKE_UNUSED),
        "tmux": tmux.path(),
        "tmuxConf": "/store/tmux.conf",
        "bash": "/store/bash",
        "vim": "/store/vim",
        "sshFilter": sibling("ssh-filter"),
        "hostExec": sibling("host-exec"),
        "sshAgentMode": "confirm",
        "sshFetchMode": "prompt",
        "ssh": "/store/ssh",
        "gitSsh": "/store/claude-git-ssh",
        "httpsFetch": { "always": [], "withoutRelay": [] },
        "hostExecMode": "on",
        "promptMode": "terminal",
        "promptTimeout": 60,
        "helperTimeout": WAIT,
        "gatewayPort": 9,
        "gatewayDefault": false,
        "gatewayReport": false,
        "gh": false,
        "env": { "JAIL_SET": "1" },
        "passEnv": ["JAIL_PASSED"],
        "extraBindPaths": [".local/share/extra"],
        "projectsDir": home.join("Code"),
        "allowedMcpServers": { "ide": [{ "type": "http", "url": "http://127.0.0.1:1/stream" }] },
        "presets": { "anthropic": { "env": {}, "gateway": false } },
    })
}

/// What a symlink of [`Launch::link`] leads to: a path below home, or one relative to the directory
/// of the symlink.
#[derive(Clone, Copy)]
pub(crate) enum Target {
    Dir(&'static str),
    File(&'static str),
    RelativeFile(&'static str),
    Missing(&'static str),
}

pub(crate) struct Launch {
    pub(crate) base: PathBuf,
    pub(crate) home: PathBuf,
    pub(crate) repo: PathBuf,
    pub(crate) other: PathBuf,
    pub(crate) task: PathBuf,
    pub(crate) runtime: PathBuf,
    pub(crate) cwd: PathBuf,
    pub(crate) config: serde_json::Value,
    env: Vec<(&'static str, Option<OsString>)>,
    pub(crate) args: Vec<&'static str>,
    pub(crate) tmux: test_support::Tmux,
    _agent: UnixListener,
}

impl Launch {
    pub(crate) fn new() -> Self {
        let base = scratch();
        let home = base.join("home");
        let repo = home.join("repo");
        let other = home.join("Code/other");
        let task = home.join(".local/state/claude-task");
        let runtime = test_support::short_socket_dir(&base);
        let agent = runtime.join("agent.sock");

        fs::create_dir_all(repo.join("sub")).unwrap();
        fs::create_dir(repo.join(".git")).unwrap();
        fs::write(repo.join(".git/HEAD"), "").unwrap();
        fs::create_dir_all(other.join(".git")).unwrap();
        fs::write(other.join(".git/HEAD"), "").unwrap();
        fs::create_dir(home.join(".ssh")).unwrap();
        fs::create_dir_all(task.join("t")).unwrap();
        fs::create_dir_all(task.join("t.out/a")).unwrap();
        // Ends the search for a repository before it reaches one above the scratch directory.
        fs::create_dir(base.join(".git")).unwrap();
        fs::write(base.join("known_hosts"), "").unwrap();

        let tmux = test_support::Tmux::install(&base);
        let config = launch_config(&base, &home, &tmux);
        let mut env = vec![
            ("HOME", Some(home.clone().into())),
            ("XDG_RUNTIME_DIR", Some(runtime.clone().into())),
            ("SSH_AUTH_SOCK", Some(agent.clone().into())),
            ("CLAUDE_GATEWAY", None),
            ("CLAUDE_GPU", None),
            ("CLAUDE_PRESET", None),
            ("CLAUDE_SSH_AGENT", None),
            ("CLAUDE_SSH_FETCH", None),
            ("CLAUDE_HOST_EXEC", None),
            ("CLAUDE_PROMPT", None),
            ("JAIL_PASSED", Some("passed".into())),
        ];

        // A child session running this suite has these in its environment.
        env.extend(TASK_INPUTS.map(|name| (name, None)));
        env.extend(UNSET_ENV.map(|name| (name, None)));

        Self {
            env,
            args: vec!["--resume", "a b"],
            tmux,
            _agent: UnixListener::bind(agent).unwrap(),
            cwd: repo.join("sub"),
            config,
            base,
            home,
            repo,
            other,
            task,
            runtime,
        }
    }

    pub(crate) fn set(&mut self, name: &'static str, value: Option<&str>) {
        self.env.push((name, value.map(OsString::from)));
    }

    /// Makes `link`, a path below home, a symlink to `target`.
    pub(crate) fn link(&self, link: &str, target: Target) {
        let link = self.home.join(link);
        let dir = link.parent().unwrap();

        fs::create_dir_all(dir).unwrap();

        let to = match target {
            Target::Dir(path) | Target::File(path) | Target::Missing(path) => self.home.join(path),
            Target::RelativeFile(path) => path.into(),
        };
        let real = dir.join(&to);

        match target {
            Target::Dir(_) => fs::create_dir_all(real).unwrap(),
            Target::File(_) | Target::RelativeFile(_) => {
                fs::create_dir_all(real.parent().unwrap()).unwrap();
                fs::write(real, "").unwrap();
            }
            Target::Missing(_) => {}
        }

        symlink(to, link).unwrap();
    }

    pub(crate) fn touch(&self, name: &str) {
        fs::write(self.base.join(name), "").unwrap();
    }

    pub(crate) fn config_path(&self) -> PathBuf {
        self.base.join("config.json")
    }

    /// The broker's options that let it start jobs.
    pub(crate) fn job_options(&self) -> String {
        format!(
            "--launcher {} --config {} --systemctl {}",
            fs::canonicalize(CLAUDE_JAIL).unwrap().display(),
            self.config_path().display(),
            self.base.join("systemctl").display()
        )
    }

    pub(crate) fn command(&self) -> Command {
        let mut command = self.launcher();

        command.arg(self.config_path()).args(&self.args);

        command
    }

    /// `claude-jail` without arguments, in the environment of a launch.
    pub(crate) fn launcher(&self) -> Command {
        let mut command = Command::new(CLAUDE_JAIL);

        fs::write(self.config_path(), self.config.to_string()).unwrap();
        command
            .current_dir(&self.cwd)
            .stdout(File::create(self.base.join("stdout")).unwrap())
            .stderr(File::create(self.base.join("stderr")).unwrap());

        for (name, value) in &self.env {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }

        command
    }

    pub(crate) fn start(&self) -> Child {
        self.command().spawn().unwrap()
    }

    pub(crate) fn run_on_terminal(&self) -> (Option<i32>, String, u32) {
        let pty = openpty(None, None).unwrap();
        let mut command = self.command();

        command
            .stdin(pty.slave.try_clone().unwrap())
            .stdout(pty.slave.try_clone().unwrap())
            .stderr(pty.slave);

        let mut child = command.spawn().unwrap();
        let status = exit(&mut child);
        let mut shown = Vec::new();

        // Other tests' children may inherit the pty's slave, so a blocking read could wait forever.
        fcntl(&pty.master, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
        let _ = File::from(pty.master).read_to_end(&mut shown);

        (
            status.code(),
            String::from_utf8_lossy(&shown).replace("\r\n", "\n"),
            child.id(),
        )
    }

    pub(crate) fn tmux_dir(&self) -> PathBuf {
        self.runtime.join("claude-tmux")
    }

    pub(crate) fn run(&self) -> (Option<i32>, String) {
        let status = exit(&mut self.start());

        (status.code(), self.read("stdout"))
    }

    pub(crate) fn read(&self, name: &str) -> String {
        fs::read_to_string(self.base.join(name)).unwrap_or_default()
    }

    pub(crate) fn run_argv(&self) -> Vec<String> {
        self.read("run.argv").lines().map(str::to_owned).collect()
    }

    pub(crate) fn helpers(&self) -> Vec<(i32, String)> {
        self.read("cat.log")
            .lines()
            .map(|line| {
                let (pid, argv) = line.split_once(' ').unwrap();

                (pid.parse().unwrap(), argv.to_owned())
            })
            .collect()
    }

    pub(crate) fn assert_refused(&self, message: &str) {
        assert_eq!(
            self.run(),
            (Some(2), message.to_owned()),
            "{}",
            self.read("stderr")
        );
        assert!(self.run_argv().is_empty());
    }

    pub(crate) fn assert_root(&self, root: &Path, stdout: &str) {
        assert_eq!(
            self.run(),
            (Some(7), stdout.to_owned()),
            "{}",
            self.read("stderr")
        );

        let argv = self.run_argv();

        assert!(
            property(&argv, "BindPaths").starts_with(&format!("{} ", root.display())),
            "{argv:?}"
        );
    }
}

impl Drop for Launch {
    fn drop(&mut self) {
        let started = ["run.pid", "main.pid"].map(|name| self.read(name).trim().parse().ok());

        for pid in self
            .helpers()
            .into_iter()
            .map(|(pid, _)| pid)
            .chain(started.into_iter().flatten())
        {
            signal(pid, Signal::SIGKILL);
        }

        let _ = fs::remove_dir_all(&self.base);
        let _ = fs::remove_dir_all(&self.runtime);
    }
}

pub(crate) fn property<'a>(argv: &'a [String], name: &str) -> &'a str {
    argv.iter()
        .find_map(|arg| arg.strip_prefix(name)?.strip_prefix('='))
        .unwrap_or_else(|| panic!("no {name} in {argv:?}"))
}

pub(crate) fn numbers(path: &Path) -> String {
    let meta = fs::metadata(path).unwrap();

    format!("{}:{}", meta.dev(), meta.ino())
}

pub(crate) fn checked(argv: &[String]) -> Vec<String> {
    let start = argv
        .iter()
        .position(|arg| arg == "__NIXOS_SET_ENVIRONMENT_DONE=1")
        .unwrap();
    let (head, list) = argv[start + 1..].split_at(3);
    let end = list.iter().position(|arg| arg == "--").unwrap();

    assert_eq!(argv[..4], ["--user", "-t", "-G", "--expand-environment=no"]);
    assert_eq!(
        head,
        [
            "--".into(),
            fs::canonicalize(CLAUDE_JAIL).unwrap().display().to_string(),
            "check".into()
        ]
    );

    list[..end].to_vec()
}

fn check_list(paths: &[&Path]) -> Vec<String> {
    paths
        .iter()
        .map(|path| format!("{}:{}", numbers(path), path.display()))
        .collect()
}

impl Launch {
    pub(crate) fn guarded(&self, repos: &[&Path]) -> Vec<(PathBuf, bool)> {
        let claude = self.home.join(".claude");

        repos
            .iter()
            .flat_map(|repo| {
                let git = repo.join(".git");

                [
                    (git.clone(), true),
                    (git.join("config"), false),
                    (git.join("config.worktree"), false),
                    (git.join("hooks"), false),
                    (git.join("commondir"), false),
                ]
            })
            .chain(
                [
                    ("ide", false),
                    ("settings.json", false),
                    ("CLAUDE.md", false),
                    ("agents", false),
                    ("skills", false),
                    ("rules", false),
                    ("commands", false),
                    ("output-styles", false),
                    ("workflows", false),
                    ("monitors", false),
                    ("hooks", false),
                    ("plugins", false),
                    ("plugins/data", true),
                ]
                .map(|(name, writable)| (claude.join(name), writable)),
            )
            .collect()
    }

    pub(crate) fn writable_binds(&self, repos: &[&Path]) -> String {
        joined_binds(&self.guarded(repos), true)
    }

    pub(crate) fn read_only_binds(&self, repos: &[&Path]) -> String {
        joined_binds(&self.guarded(repos), false)
    }

    pub(crate) fn paste_dir(&self) -> PathBuf {
        self.home.join(".local/state/claude-paste")
    }

    pub(crate) fn checks(&self, root: &Path, repos: &[&Path], rest: &[&Path]) -> Vec<String> {
        let guarded = self.guarded(repos);
        let paste = self.paste_dir();
        let mut paths = vec![root];

        paths.extend(guarded.iter().map(|(path, _)| path.as_path()));
        paths.extend(rest);
        paths.push(&paste);

        self.checks_of(&paths)
    }

    // The jail's cache follows the root, held as the host's source at the jail's ~/.cache.
    pub(crate) fn checks_of(&self, paths: &[&Path]) -> Vec<String> {
        let cache = self.home.join(".cache");
        let mut list = check_list(paths);

        list.insert(
            1,
            format!(
                "{}:{}",
                numbers(&cache.join("claude-jail")),
                cache.display()
            ),
        );

        list
    }
}

pub(crate) fn joined_binds(entries: &[(PathBuf, bool)], writable: bool) -> String {
    joined_paths(
        entries
            .iter()
            .filter(|(_, rw)| *rw == writable)
            .map(|(path, _)| path.clone()),
    )
}

fn joined_paths(paths: impl IntoIterator<Item = PathBuf>) -> String {
    let paths: Vec<String> = paths
        .into_iter()
        .map(|path| path.display().to_string())
        .collect();

    paths.join(" ")
}

pub(crate) fn without_projects_dir(f: &mut Launch) {
    f.config.as_object_mut().unwrap().remove("projectsDir");
}

pub(crate) fn scratch() -> PathBuf {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(unique("cj"));

    fs::create_dir_all(&base).unwrap();

    base
}

pub(crate) fn fake(base: &Path, name: &str, script: &str) -> PathBuf {
    let path = base.join(name);

    test_support::install_executable(&path, &script.replace("@base@", &base.to_string_lossy()));

    path
}

// Some build sandboxes refuse user namespaces or mounts in them, so tests that need them skip
// there.
pub(crate) fn no_userns_mounts() -> bool {
    static NO_USERNS_MOUNTS: OnceLock<bool> = OnceLock::new();

    *NO_USERNS_MOUNTS.get_or_init(|| {
        let maps = identity_maps();
        let mut command = Command::new("true");

        // SAFETY: `enter` and `mount` only make syscalls on data built before the fork.
        unsafe {
            command.pre_exec(move || {
                enter(CloneFlags::CLONE_NEWUSER | CloneFlags::CLONE_NEWNS, &maps)?;
                mount(
                    Some("devpts"),
                    "/dev/pts",
                    Some("devpts"),
                    MsFlags::MS_NOSUID | MsFlags::MS_NOEXEC,
                    Some("newinstance,ptmxmode=0666,mode=620"),
                )?;
                Ok(())
            });
        }

        let refused = match command.status() {
            Ok(_) => false,
            Err(error)
                if [libc::EPERM, libc::ENOSPC, libc::EACCES]
                    .contains(&error.raw_os_error().unwrap_or(0)) =>
            {
                true
            }
            Err(error) => panic!("probing user namespaces failed: {error}"),
        };

        if refused {
            eprintln!("skipped: this environment refuses user namespaces or mounts in them");
        }

        refused
    })
}

pub(crate) fn identity_maps() -> [(&'static CStr, CString); 3] {
    [
        (c"/proc/self/setgroups", c"deny".into()),
        (
            c"/proc/self/uid_map",
            CString::new(format!("{0} {0} 1", geteuid())).unwrap(),
        ),
        (
            c"/proc/self/gid_map",
            CString::new(format!("{0} {0} 1", getegid())).unwrap(),
        ),
    ]
}

// Runs between fork and exec, so it makes syscalls only.
pub(crate) fn enter(flags: CloneFlags, maps: &[(&CStr, CString)]) -> io::Result<()> {
    unshare(flags)?;

    for (path, map) in maps {
        let fd = open(*path, OFlag::O_WRONLY | OFlag::O_CLOEXEC, Mode::empty())?;

        write(fd, map.as_bytes())?;
    }

    Ok(())
}

pub(crate) fn signal(pid: i32, signal: Signal) {
    let _ = kill(Pid::from_raw(pid), signal);
}

pub(crate) fn exit(child: &mut Child) -> ExitStatus {
    assert!(
        test_support::wait_until(|| child.try_wait().unwrap().is_some(), WAIT),
        "no claude-jail exit"
    );

    child.wait().unwrap()
}
