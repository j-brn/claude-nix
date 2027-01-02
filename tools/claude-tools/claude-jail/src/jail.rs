//! The jail unit and its network helper: the `systemd-run` command line and the
//! watcher that starts `claude-jail net` once the unit has its namespaces.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

use host_service::{TMUX_ENV, task, without_ld};
use nix::unistd::Pid;

use crate::config::Config;
use crate::job::{Job, SHELL};
use crate::net::parse_pid;
use crate::task_binds::task_env;

pub(crate) const TICK: Duration = Duration::from_millis(200);
const WATCH_TRIES: u32 = 50;

const SANDBOX: [&str; 8] = [
    "Nice=10",
    "PrivateNetwork=yes",
    "PrivateTmp=yes",
    "PrivatePIDs=yes",
    "PrivateDevices=yes",
    "NoNewPrivileges=yes",
    "KeyringMode=private",
    "ProtectHome=tmpfs",
];
// Host daemons listen under /run (the rootful docker, nscd, clamd, polkit), so the jail gets an
// empty /run with only what it uses bound back.
pub(crate) const RUN_KEPT: [&str; 4] = [
    "/run/current-system",
    "/run/wrappers",
    "-/run/opengl-driver",
    "-/run/claude-docker",
];
const PROTECT: [&str; 4] = [
    "ProtectSystem=strict",
    "ProtectKernelTunables=yes",
    "ProtectControlGroups=yes",
    // Crash entries hold the environment of the crashed program, so other programs' tokens.
    "InaccessiblePaths=-/var/lib/systemd/coredump -/var/log/journal",
];
const DOCKER_HOST: &str = "DOCKER_HOST=unix:///run/claude-docker/docker.sock";
const ENVIRONMENT_DONE: &str = "__NIXOS_SET_ENVIRONMENT_DONE=1";
const JOB: [&str; 4] = [
    "RemainAfterExit=yes",
    "TimeoutStopSec=120",
    "ManagedOOMPreference=avoid",
    "StandardInput=null",
];
// A job outlives its session, so it gets nothing that belongs to one; the user manager's own
// environment may hold some of these too.
const SESSION_ENV: [&str; 18] = [
    "SSH_AUTH_SOCK",
    "CLAUDE_SSH_AGENT_MODE",
    "GIT_SSH_COMMAND",
    "GIT_SSH_VARIANT",
    "CLAUDE_SSH_FETCH_SOCK",
    "CLAUDE_SSH_KNOWN_HOSTS",
    "CLAUDE_HOST_EXEC_SOCK",
    "CLAUDE_GITHUB_MCP_SOCK",
    "CLAUDE_JAIL_UNIT",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_GATEWAY_KEY_FILE",
    task::ENV_SSH_AGENT,
    task::ENV_SSH_FETCH,
    task::ENV_HOST_EXEC,
    task::ENV_GATEWAY,
    task::ENV_PRESET,
    task::ENV_BIND_RO,
    task::ENV_BIND_RW,
];

pub(crate) struct Jail<'a> {
    pub(crate) config: &'a Config,
    pub(crate) config_path: PathBuf,
    pub(crate) exe: PathBuf,
    // The session's process id or the job's id, which name the units.
    pub(crate) id: String,
    pub(crate) unit: String,
    pub(crate) job: Option<Job>,
    pub(crate) home: PathBuf,
    pub(crate) cwd: PathBuf,
    pub(crate) rt: PathBuf,
    pub(crate) path: OsString,
    pub(crate) pass_env: Vec<(String, OsString)>,
    pub(crate) bind: Vec<(PathBuf, PathBuf)>,
    // Apart from `bind`, whose sources the host command broker takes as writable from the jail.
    pub(crate) gpu: Vec<PathBuf>,
    pub(crate) read_only: Vec<PathBuf>,
    pub(crate) gateway_key: Option<PathBuf>,
    pub(crate) preset_env: &'a BTreeMap<String, String>,
    pub(crate) ssh_mode: String,
    pub(crate) agent_sock: PathBuf,
    pub(crate) fetch_sock: Option<PathBuf>,
    pub(crate) host_sock: PathBuf,
    pub(crate) github_sock: PathBuf,
    pub(crate) role: String,
    pub(crate) held: Vec<(PathBuf, u64, u64, File)>,
}

impl Jail<'_> {
    pub(crate) fn watch(&self, run: &mut Child) {
        let systemctl = &self.config.systemctl;
        let service = format!("{}.service", self.unit);
        let own_net = namespace("self", "net");
        let own_pid = namespace("self", "pid");

        // MainPID starts as the executor, with its own netns but not yet the new pid namespace;
        // pasta quits when its target exits, so attach only once both are in place.
        for _ in 0..WATCH_TRIES {
            if !matches!(run.try_wait(), Ok(None)) {
                return;
            }

            if let Some(pid) = main_pid(systemctl, &service) {
                let entered = |kind, own: &Option<PathBuf>| {
                    namespace(&pid.to_string(), kind).is_some_and(|ns| own.as_ref() != Some(&ns))
                };

                if entered("net", &own_net)
                    && entered("pid", &own_pid)
                    && quiet(systemctl, &["--user", "is-active", "--quiet", &service])
                {
                    // A helper that fails to start leaves the jail without a route, which its payload reports.
                    let _ = self.net(pid).spawn();

                    return;
                }
            }

            thread::sleep(TICK);
        }
    }

    pub(crate) fn systemd_run(&self, args: &[OsString]) -> Command {
        let config = self.config;
        let mut run = Command::new(&config.systemd_run);

        run.arg("--user")
            .args(if self.job.is_some() {
                &["--quiet"][..]
            } else {
                &["-t", "-G"]
            })
            .arg("--expand-environment=no")
            .arg(format!("--unit={}", self.unit))
            .arg(format!("--slice={}", host_service::job::SLICE));
        self.add_properties(&mut run);
        self.add_environment(&mut run);
        self.add_payload(&mut run, args);

        run
    }

    fn add_properties(&self, run: &mut Command) {
        let config = self.config;

        for property in SANDBOX {
            run.args(["-p", property]);
        }

        run.arg("-p")
            .arg(pair("TemporaryFileSystem", tmpfs_path(&self.home)));

        run.args(["-p", "TemporaryFileSystem=/run:ro"]);
        // PrivateDevices keeps the host's /dev/shm, the shared memory of the user's programs.
        run.args(["-p", "TemporaryFileSystem=/dev/shm:mode=1777"]);

        for property in PROTECT {
            run.args(["-p", property]);
        }

        run.arg("-p")
            .arg(pair("UnsetEnvironment", self.unset_env().join(" ")));

        if let Some(job) = &self.job {
            let mut log = OsString::from("append:");

            log.push(&job.log);

            for property in JOB {
                run.args(["-p", property]);
            }

            for stream in ["StandardOutput", "StandardError"] {
                run.arg("-p").arg(pair(stream, &log));
            }
        }

        let bind = self
            .bind
            .iter()
            .map(|(source, target)| {
                if source == target {
                    escaped(source)
                } else {
                    mapped(source, target)
                }
            })
            .chain(self.gpu.iter().map(escaped));
        let read_only = self
            .read_only
            .iter()
            .map(escaped)
            .chain(RUN_KEPT.map(escaped))
            .chain([
                // The whole directory, so resolved's varlink socket cannot resolve names on the host past pasta.
                mapped(&config.resolve_dir, "/run/systemd/resolve"),
                // Store files show as nobody in the jail's user namespace, and OpenSSH rejects
                // Included files not owned by root or the user.
                mapped(&config.ssh_config, "/etc/ssh/ssh_config"),
            ]);

        run.arg("-p")
            .arg(pair("BindPaths", joined(bind)))
            .arg("-p")
            .arg(pair("BindReadOnlyPaths", joined(read_only)))
            .arg("-p")
            .arg(pair("WorkingDirectory", &self.cwd));
    }

    // The launcher's tmux server must stay out of the jail's reach.
    fn unset_env(&self) -> Vec<&'static str> {
        let session: [&[_]; 2] = [&SESSION_ENV, &task::ENV];

        [&TMUX_ENV[..], &["CLAUDE_JAIL_ARGS"]]
            .into_iter()
            .chain(session.into_iter().filter(|_| self.job.is_some()))
            .flatten()
            .copied()
            .collect()
    }

    fn add_environment(&self, run: &mut Command) {
        let config = self.config;

        run.arg("-E")
            .arg(pair("EDITOR", &config.vim))
            .arg("-E")
            .arg(pair("SHELL", &config.bash));

        let mut path = OsString::new();

        if self.job.is_none() {
            path.push(&config.host_run_bin);
            path.push(":");
        }

        path.push(&self.path);
        // Last, so that a Python of the user's profile or a dev shell wins.
        path.push(":");
        path.push(&config.python_bin);
        run.arg("-E").arg(pair("PATH", &path));

        let unset = self.unset_env();

        for (name, value) in &self.pass_env {
            if !unset.contains(&name.as_str()) {
                run.arg("-E").arg(pair(name, value));
            }
        }

        if let Some(key) = &self.gateway_key {
            let url = format!("http://127.0.0.1:{}", config.gateway_port);

            run.arg("-E")
                .arg(pair("ANTHROPIC_BASE_URL", &url))
                .arg("-E")
                .arg(pair("CLAUDE_GATEWAY_KEY_FILE", key));
        }

        self.add_git_config(run);

        // A later -E wins, so the preset follows the launching shell's variables and config.env.
        for (name, value) in config.env.iter().chain(self.preset_env) {
            if !unset.contains(&name.as_str()) {
                run.arg("-E").arg(pair(name, value));
            }
        }

        for (name, value) in task_env(&self.role) {
            run.arg("-E").arg(pair(name, value));
        }

        if !self.gpu.is_empty() {
            run.arg("-E")
                .arg(pair(task::ENV_GPU, "1"))
                .arg("-E")
                .arg(pair("CUDA_CACHE_PATH", self.home.join(".cache/cuda")));
        }

        if self.job.is_some() {
            run.args(["-E", "PYTHONUNBUFFERED=1"]);
        } else {
            self.add_sockets(run);
        }

        run.args(["-E", DOCKER_HOST, "-E", ENVIRONMENT_DONE]);
    }

    fn add_sockets(&self, run: &mut Command) {
        let config = self.config;

        run.arg("-E")
            .arg(pair("SSH_AUTH_SOCK", &self.agent_sock))
            .arg("-E")
            .arg(pair("CLAUDE_SSH_AGENT_MODE", &self.ssh_mode));

        if let Some(sock) = &self.fetch_sock {
            run.arg("-E")
                .arg(pair("GIT_SSH_COMMAND", &config.git_ssh))
                .args(["-E", "GIT_SSH_VARIANT=ssh", "-E"])
                .arg(pair("CLAUDE_SSH_FETCH_SOCK", sock));
        }

        run.arg("-E")
            .arg(pair("CLAUDE_SSH_KNOWN_HOSTS", &config.known_hosts))
            .arg("-E")
            .arg(pair("CLAUDE_HOST_EXEC_SOCK", &self.host_sock))
            .arg("-E")
            .arg(pair("CLAUDE_GITHUB_MCP_SOCK", &self.github_sock))
            .arg("-E")
            .arg(pair("CLAUDE_JAIL_UNIT", &self.unit));
    }

    fn add_git_config(&self, run: &mut Command) {
        let fetch = &self.config.https_fetch;
        // `always` holds the hosts outside the known hosts, which the relay declines.
        let rules: Vec<_> = fetch
            .always
            .iter()
            .chain(
                fetch
                    .without_relay
                    .iter()
                    .filter(|_| self.fetch_sock.is_none()),
            )
            .collect();

        if !rules.is_empty() {
            run.arg("-E")
                .arg(pair("GIT_CONFIG_COUNT", rules.len().to_string()));
        }

        for (i, rule) in rules.iter().enumerate() {
            run.arg("-E")
                .arg(pair(&format!("GIT_CONFIG_KEY_{i}"), &rule.key))
                .arg("-E")
                .arg(pair(&format!("GIT_CONFIG_VALUE_{i}"), &rule.value));
        }

        if !fetch.always.is_empty() || !fetch.without_relay.is_empty() {
            run.args(["-E", "GIT_TERMINAL_PROMPT=0"]);
        }
    }

    fn add_payload(&self, run: &mut Command, args: &[OsString]) {
        run.arg("--").arg(&self.exe).arg("check");

        for (path, dev, ino, _) in &self.held {
            let mut triple = OsString::from(format!("{dev}:{ino}:"));

            triple.push(path);
            run.arg(triple);
        }

        run.arg("--");

        if let Some(job) = &self.job {
            run.arg(&self.config.wait_for_route)
                .arg(&self.config.bash)
                .args(["-c", SHELL, "bash", &job.cmd]);

            return;
        }

        // PrivatePIDs leaves no controlling tty, so resizes would never send SIGWINCH; setsid --ctty restores it.
        run.arg(&self.config.setsid)
            .arg("--ctty")
            .arg(&self.config.claude)
            .args(args);
    }

    pub(crate) fn net(&self, main_pid: Pid) -> Command {
        let config = self.config;
        let unit = &self.unit;
        // The terminal's SIGHUP would end the helper, and with it the runtime dir and /ide relay, before the jail is gone.
        let mut net = Command::new(&config.setsid);

        net.arg(&config.systemd_cat)
            .args(["-t", "claude-jail-net"])
            .arg(&config.systemd_run)
            .args(["--user", "--scope", "--quiet"])
            .arg(format!("--unit=claude-net-{}", self.id));

        // systemd would stop a bound helper first and leave a stopping job without its network; pasta
        // ends with the main process anyway.
        if self.job.is_none() {
            net.arg("-p")
                .arg(format!("BindsTo={unit}.service"))
                .arg("-p")
                .arg(format!("After={unit}.service"));
        }

        net.arg(&self.exe)
            .arg("net")
            .args(self.job.iter().map(|_| "--no-ide"))
            .arg(&self.config_path)
            .arg(&self.rt)
            .arg(main_pid.to_string())
            .stdin(Stdio::null())
            .stderr(Stdio::null());

        net
    }
}

fn pair(name: &str, value: impl AsRef<OsStr>) -> OsString {
    let mut pair = OsString::from(name);

    pair.push("=");
    pair.push(value);

    pair
}

fn joined(entries: impl Iterator<Item = Vec<u8>>) -> OsString {
    use std::os::unix::ffi::OsStringExt;

    OsString::from_vec(entries.collect::<Vec<_>>().join(&b' '))
}

// systemd-run splits BindPaths at whitespace and ':' and unquotes, taking any byte after a backslash literally.
fn escaped(path: impl AsRef<OsStr>) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    let mut out = Vec::new();

    for &byte in path.as_ref().as_bytes() {
        if b" \t\n\r:\\'\"".contains(&byte) {
            out.push(b'\\');
        }
        out.push(byte);
    }

    out
}

// TemporaryFileSystem unquotes at whitespace, then splits at ':' while taking a byte after a
// backslash literally again, so the path is escaped twice.
fn tmpfs_path(path: &Path) -> OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    OsString::from_vec(escaped(OsStr::from_bytes(&escaped(path))))
}

fn mapped(source: impl AsRef<OsStr>, target: impl AsRef<OsStr>) -> Vec<u8> {
    [escaped(source), b":".into(), escaped(target)].concat()
}

fn namespace(pid: &str, kind: &str) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/ns/{kind}")).ok()
}

pub(crate) fn main_pid(systemctl: &str, service: &str) -> Option<Pid> {
    let output = without_ld(&mut Command::new(systemctl))
        .args(["--user", "show", "-P", "MainPID", service])
        .stderr(Stdio::null())
        .output()
        .ok()?;

    parse_pid(String::from_utf8_lossy(&output.stdout).trim_end_matches('\n'))
}

fn quiet(systemctl: &str, args: &[&str]) -> bool {
    without_ld(&mut Command::new(systemctl))
        .args(args)
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{GitConfig, HttpsFetch};
    use std::num::NonZeroU32;

    static NO_PRESET_ENV: BTreeMap<String, String> = BTreeMap::new();

    fn config() -> Config {
        Config {
            systemctl: "/store/systemctl".into(),
            systemd_run: "/store/systemd-run".into(),
            systemd_cat: "/store/systemd-cat".into(),
            setsid: "/store/setsid".into(),
            resolve_dir: "/store/resolve".into(),
            ssh_config: "/store/ssh_config".into(),
            known_hosts: "/store/known_hosts".into(),
            claude: "/store/claude-loop/bin/claude".into(),
            wait_for_route: "/store/wait-for-route".into(),
            host_run_bin: "/store/host-run/bin".into(),
            python_bin: "/store/python/bin".into(),
            zenity: "/store/zenity".into(),
            tmux: "/store/tmux".into(),
            tmux_conf: "/store/tmux.conf".into(),
            bash: "/store/bash".into(),
            vim: "/store/vim".into(),
            ssh_filter: "/store/ssh-filter".into(),
            host_exec: "/store/host-exec".into(),
            github_mcp: None,
            ssh_agent_mode: "confirm".into(),
            ssh_agent_unlock: None,
            unlock_phrase_file: None,
            ssh_fetch_mode: "relay".into(),
            ssh: "/store/ssh".into(),
            git_ssh: "/store/claude-git-ssh".into(),
            https_fetch: HttpsFetch {
                always: vec![],
                without_relay: vec![],
            },
            host_exec_mode: "on".into(),
            prompt_mode: "terminal".into(),
            prompt_timeout: NonZeroU32::new(60).unwrap(),
            helper_timeout: NonZeroU32::new(5).unwrap(),
            gateway_port: 18317,
            gateway_default: false,
            gateway_report: false,
            gh: false,
            env: BTreeMap::from([
                ("A".into(), "1".into()),
                ("B".into(), "x y".into()),
                (
                    "CLAUDE_JAIL_ARGS".into(),
                    "/run/user/1000/claude-tmux/7.args".into(),
                ),
            ]),
            pass_env: vec![],
            extra_bind_paths: vec![],
            projects_dir: None,
            allowed_mcp_servers: BTreeMap::new(),
            presets: BTreeMap::new(),
        }
    }

    fn jail(config: &Config) -> Jail<'_> {
        Jail {
            config,
            config_path: "/store/claude-jail.json".into(),
            exe: "/store/claude-jail".into(),
            id: "7".into(),
            unit: "claude-jail-7".into(),
            job: None,
            home: "/home/u".into(),
            cwd: "/home/u/repo/sub".into(),
            rt: "/run/user/1000/claude-net/claude-jail-7".into(),
            path: "/bin:/usr/bin".into(),
            pass_env: vec![
                ("TERM_PROGRAM".into(), "kitty".into()),
                ("UNSET".into(), OsString::new()),
                (
                    "TMUX".into(),
                    "/run/user/1000/claude-tmux/7.sock,8,0".into(),
                ),
            ],
            bind: vec![
                ("/home/u/repo".into(), "/home/u/repo".into()),
                ("/home/u/.cache/claude-jail".into(), "/home/u/.cache".into()),
                (
                    "/run/user/1000/claude-ssh/claude-jail-7.sock".into(),
                    "/run/user/1000/claude-ssh/claude-jail-7.sock".into(),
                ),
            ],
            gpu: vec![],
            read_only: vec!["/nix".into(), "/home/u/.claude/ide".into()],
            gateway_key: None,
            preset_env: &NO_PRESET_ENV,
            ssh_mode: "confirm".into(),
            agent_sock: "/run/user/1000/claude-ssh/claude-jail-7.sock".into(),
            fetch_sock: None,
            host_sock: PathBuf::new(),
            github_sock: PathBuf::new(),
            role: String::new(),
            held: vec![
                ("/home/u/repo".into(), 1, 2, File::open("/").unwrap()),
                ("/home/u/.claude/ide".into(), 3, 4, File::open("/").unwrap()),
            ],
        }
    }

    fn argv(command: &Command) -> Vec<String> {
        [command.get_program()]
            .into_iter()
            .chain(command.get_args())
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    const JAIL_UNIT_ARGV: [&str; 86] = [
        "/store/systemd-run",
        "--user",
        "-t",
        "-G",
        "--expand-environment=no",
        "--unit=claude-jail-7",
        "--slice=claude.slice",
        "-p",
        "Nice=10",
        "-p",
        "PrivateNetwork=yes",
        "-p",
        "PrivateTmp=yes",
        "-p",
        "PrivatePIDs=yes",
        "-p",
        "PrivateDevices=yes",
        "-p",
        "NoNewPrivileges=yes",
        "-p",
        "KeyringMode=private",
        "-p",
        "ProtectHome=tmpfs",
        "-p",
        "TemporaryFileSystem=/home/u",
        "-p",
        "TemporaryFileSystem=/run:ro",
        "-p",
        "TemporaryFileSystem=/dev/shm:mode=1777",
        "-p",
        "ProtectSystem=strict",
        "-p",
        "ProtectKernelTunables=yes",
        "-p",
        "ProtectControlGroups=yes",
        "-p",
        "InaccessiblePaths=-/var/lib/systemd/coredump -/var/log/journal",
        "-p",
        "UnsetEnvironment=TMUX TMUX_PANE CLAUDE_JAIL_TMUX CLAUDE_JAIL_DIR \
         CLAUDE_PROMPT_DISPLAY CLAUDE_PROMPT_ORIGIN CLAUDE_JAIL_ARGS",
        "-p",
        "BindPaths=/home/u/repo /home/u/.cache/claude-jail:/home/u/.cache \
         /run/user/1000/claude-ssh/claude-jail-7.sock",
        "-p",
        "BindReadOnlyPaths=/nix /home/u/.claude/ide /run/current-system /run/wrappers \
         -/run/opengl-driver -/run/claude-docker /store/resolve:/run/systemd/resolve \
         /store/ssh_config:/etc/ssh/ssh_config",
        "-p",
        "WorkingDirectory=/home/u/repo/sub",
        "-E",
        "EDITOR=/store/vim",
        "-E",
        "SHELL=/store/bash",
        "-E",
        "PATH=/store/host-run/bin:/bin:/usr/bin:/store/python/bin",
        "-E",
        "TERM_PROGRAM=kitty",
        "-E",
        "UNSET=",
        "-E",
        "A=1",
        "-E",
        "B=x y",
        "-E",
        "SSH_AUTH_SOCK=/run/user/1000/claude-ssh/claude-jail-7.sock",
        "-E",
        "CLAUDE_SSH_AGENT_MODE=confirm",
        "-E",
        "CLAUDE_SSH_KNOWN_HOSTS=/store/known_hosts",
        "-E",
        "CLAUDE_HOST_EXEC_SOCK=",
        "-E",
        "CLAUDE_GITHUB_MCP_SOCK=",
        "-E",
        "CLAUDE_JAIL_UNIT=claude-jail-7",
        "-E",
        "DOCKER_HOST=unix:///run/claude-docker/docker.sock",
        "-E",
        "__NIXOS_SET_ENVIRONMENT_DONE=1",
        "--",
        "/store/claude-jail",
        "check",
        "1:2:/home/u/repo",
        "3:4:/home/u/.claude/ide",
        "--",
        "/store/setsid",
        "--ctty",
        "/store/claude-loop/bin/claude",
        "--resume",
        "a b",
    ];

    #[test]
    fn jail_unit_runs_claude_with_the_sandbox_properties() {
        let config = config();
        let args = [OsString::from("--resume"), OsString::from("a b")];

        assert_eq!(argv(&jail(&config).systemd_run(&args)), JAIL_UNIT_ARGV);
    }

    #[test]
    fn the_gpu_adds_its_device_nodes_and_two_variables() {
        let mut config = config();

        config.env = BTreeMap::from([("CLAUDE_GPU".into(), "0".into())]);

        let mut jail = jail(&config);

        jail.gpu = vec!["/dev/nvidiactl".into(), "/dev/nvidia0".into()];

        let argv = argv(&jail.systemd_run(&[]));
        let start = argv.iter().position(|arg| arg == "CLAUDE_GPU=0").unwrap() + 1;

        assert!(
            argv.contains(
                &"BindPaths=/home/u/repo /home/u/.cache/claude-jail:/home/u/.cache \
                  /run/user/1000/claude-ssh/claude-jail-7.sock /dev/nvidiactl /dev/nvidia0"
                    .into()
            ),
            "{argv:?}"
        );
        // systemd-run keeps the last -E.
        assert_eq!(
            argv[start..start + 4],
            [
                "-E",
                "CLAUDE_GPU=1",
                "-E",
                "CUDA_CACHE_PATH=/home/u/.cache/cuda",
            ]
        );
    }

    #[test]
    fn bind_entries_escape_separators_and_quotes() {
        let mut config = config();

        config.resolve_dir = "/store/re solve".into();

        let mut jail = jail(&config);

        jail.bind = vec![
            ("/home/u/my repo".into(), "/home/u/my repo".into()),
            ("/home/u/a:b\tc\nd\re".into(), "/home/u/a:b\tc\nd\re".into()),
            (
                "/home/u/a b/.cache/claude-jail".into(),
                "/home/u/a b/.cache".into(),
            ),
        ];
        jail.read_only = vec!["/home/u/x'y\"z\\w".into()];

        let argv = argv(&jail.systemd_run(&[]));

        assert!(
            argv.contains(
                &"BindPaths=/home/u/my\\ repo /home/u/a\\:b\\\tc\\\nd\\\re \
              /home/u/a\\ b/.cache/claude-jail:/home/u/a\\ b/.cache"
                    .into()
            )
        );
        assert!(
            argv.contains(
                &"BindReadOnlyPaths=/home/u/x\\'y\\\"z\\\\w /run/current-system /run/wrappers \
              -/run/opengl-driver -/run/claude-docker /store/re\\ solve:/run/systemd/resolve \
              /store/ssh_config:/etc/ssh/ssh_config"
                    .into()
            )
        );
    }

    #[test]
    fn temporary_file_system_escapes_home_for_both_passes() {
        let config = config();
        let mut jail = jail(&config);

        jail.home = "/home/a b:c\\d'e".into();

        assert!(
            argv(&jail.systemd_run(&[]))
                .contains(&r"TemporaryFileSystem=/home/a\\\ b\\\:c\\\\d\\\'e".into())
        );
    }

    #[test]
    fn gateway_env_follows_the_passed_variables() {
        let config = config();
        let mut jail = jail(&config);

        jail.gateway_key = Some("/home/u/.local/state/claude-gateway/api-key".into());

        let argv = argv(&jail.systemd_run(&[]));
        let start = argv.iter().position(|arg| arg == "UNSET=").unwrap() + 1;

        assert_eq!(
            argv[start..start + 6],
            [
                "-E",
                "ANTHROPIC_BASE_URL=http://127.0.0.1:18317",
                "-E",
                "CLAUDE_GATEWAY_KEY_FILE=/home/u/.local/state/claude-gateway/api-key",
                "-E",
                "A=1",
            ]
        );
    }

    #[test]
    fn rules_only_without_the_relay_leave_the_relay_just_the_prompt_setting() {
        let mut config = config();

        config.https_fetch.without_relay = vec![GitConfig {
            key: "url.https://b/.insteadOf".into(),
            value: "git@b:".into(),
        }];

        let mut jail = jail(&config);

        jail.fetch_sock = Some("/run/user/1000/claude-ssh/claude-jail-7-fetch.sock".into());

        let argv = argv(&jail.systemd_run(&[]));
        let start = argv.iter().position(|arg| arg == "UNSET=").unwrap() + 1;

        assert_eq!(
            argv[start..start + 4],
            ["-E", "GIT_TERMINAL_PROMPT=0", "-E", "A=1"]
        );
        assert!(
            !argv.iter().any(|arg| arg.starts_with("GIT_CONFIG_")),
            "{argv:?}"
        );
    }

    #[test]
    fn a_job_that_never_gets_ready_is_an_error() {
        let mut config = config();

        config.systemctl = "/nonexistent".into();

        assert_eq!(
            jail(&config).attach(Duration::ZERO),
            Err("the job did not get ready for its network in time".into())
        );
    }

    #[test]
    fn network_helper_is_bound_to_the_jail_unit() {
        let config = config();

        assert_eq!(
            argv(&jail(&config).net(Pid::from_raw(4242))),
            [
                "/store/setsid",
                "/store/systemd-cat",
                "-t",
                "claude-jail-net",
                "/store/systemd-run",
                "--user",
                "--scope",
                "--quiet",
                "--unit=claude-net-7",
                "-p",
                "BindsTo=claude-jail-7.service",
                "-p",
                "After=claude-jail-7.service",
                "/store/claude-jail",
                "net",
                "/store/claude-jail.json",
                "/run/user/1000/claude-net/claude-jail-7",
                "4242",
            ]
        );
    }
}
