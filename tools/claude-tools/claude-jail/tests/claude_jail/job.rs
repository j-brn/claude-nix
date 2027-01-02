use std::fs::{self, DirBuilder, File, Permissions};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use host_service::job::{self, Record};
use nix::sched::CloneFlags;
use nix::sys::signal::Signal;
use nix::sys::stat::{Mode, SFlag, mknod};
use test_support::{WAIT, bash, wait_until};

use crate::fixture::{
    CLAUDE_JAIL, FAKE_UNUSED, Launch, READ_ONLY_TAIL, Target, enter, exit, fake, identity_maps,
    no_userns_mounts, numbers, property, signal,
};

const ID: &str = "1766650000-42";
const CMD: &str = "python train.py \"$X\" ${Y}; echo $$ %h";

// Starts a stand-in for the unit's process that waits for its route, unless `ended` exists, and
// answers for the network helper's scope with the exit code in `net-exit`.
const SYSTEMD_RUN: &str = r#"#!/bin/sh
case "$*" in
  *" --scope "*)
    printf '%s\n' "$@" > '@base@/net.argv'
    exit "$(cat '@base@/net-exit')"
    ;;
esac
printf '%s\n' "$@" > '@base@/run.argv'
if [ -e '@base@/no-unit' ]; then
  echo 'Failed to start transient service unit: no bus' >&2
  exit 1
fi
[ -e '@base@/ended' ] && exit 0
'@base@/wait-for-route' > /dev/null 2>&1 &
echo $! > '@base@/main.pid'
"#;
const WAIT_FOR_ROUTE: &str = "#!/bin/sh\nwhile :; do sleep 0.2; done\n";
const EXEC: &str = "#!/bin/sh\nexec \"$@\"\n";

pub(crate) struct Fixture {
    pub(crate) launch: Launch,
    record: Record,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let mut f = Launch::new();
        let meta = fs::metadata(&f.repo).unwrap();

        f.config["systemdRun"] = serde_json::json!(fake(&f.base, "job-run", SYSTEMD_RUN));
        f.config["setsid"] = serde_json::json!(fake(&f.base, "job-setsid", EXEC));
        f.config["waitForRoute"] =
            serde_json::json!(fake(&f.base, "wait-for-route", WAIT_FOR_ROUTE));
        fs::create_dir(f.home.join(".cache")).unwrap();
        fs::write(f.base.join("net-exit"), "0").unwrap();
        set_state(&f, "active", "running", 0, 0);

        let record = Record {
            id: ID.into(),
            name: "train".into(),
            root: f.repo.to_str().unwrap().into(),
            dev: meta.dev(),
            ino: meta.ino(),
            git: true,
            cwd: f.repo.join("sub").to_str().unwrap().into(),
            cmd: CMD.into(),
            reason: "train the model overnight".into(),
            gpu: false,
            started: 1_766_650_000,
        };

        Self { launch: f, record }
    }

    fn dir(&self) -> PathBuf {
        job::dir(&self.launch.home, ID)
    }

    /// Runs the launcher for the job, which must print nothing on stdout, and returns its exit
    /// code and stderr.
    pub(crate) fn run(&self) -> (Option<i32>, String) {
        write_record(&self.launch.home, &self.record);

        let mut child = self
            .launch
            .launcher()
            .arg("job")
            .arg(self.launch.config_path())
            .arg(self.dir())
            .spawn()
            .unwrap();
        let status = exit(&mut child);

        assert_eq!(self.launch.read("stdout"), "");

        (status.code(), self.launch.read("stderr"))
    }

    fn set_root(&mut self, root: &Path) {
        let meta = fs::metadata(root).unwrap();

        self.record.root = root.to_str().unwrap().into();
        self.record.cwd.clone_from(&self.record.root);
        (self.record.dev, self.record.ino) = (meta.dev(), meta.ino());
        self.record.git = false;
    }

    pub(crate) fn assert_fails(&self, message: &str) {
        assert_eq!(self.run(), (Some(1), format!("claude-jail: {message}\n")));
    }

    fn unit_calls(&self) -> Vec<String> {
        self.launch
            .read("systemctl.log")
            .lines()
            .filter(|call| call.starts_with("--user ") && !call.contains(" show "))
            .map(str::to_owned)
            .collect()
    }
}

fn write_record(home: &Path, record: &Record) {
    let dir = job::dir(home, &record.id);
    let file = dir.join(job::RECORD);

    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .unwrap();
    fs::write(&file, serde_json::to_string(record).unwrap()).unwrap();
    fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();
    File::options()
        .append(true)
        .create(true)
        .open(dir.join(job::LOG))
        .unwrap();
}

fn set_state(f: &Launch, active: &str, sub: &str, code: i32, status: i32) {
    fs::write(
        f.base.join("states"),
        format!(
            "Id=claude-job-{ID}.service\nActiveState={active}\nSubState={sub}\n\
             ExecMainCode={code}\nExecMainStatus={status}\nExecMainExitTimestamp=\n"
        ),
    )
    .unwrap();
}

#[test]
fn starts_the_unit_and_attaches_its_network() {
    let f = Fixture::new();

    assert_eq!(f.run(), (Some(0), String::new()));

    let l = &f.launch;
    let argv = l.run_argv();
    let (home, repo) = (l.home.display(), l.repo.display());
    let log = f.dir().join(job::LOG);

    assert_eq!(
        argv[..5],
        [
            "--user",
            "--quiet",
            "--expand-environment=no",
            &format!("--unit=claude-job-{ID}"),
            "--slice=claude.slice"
        ]
    );

    for expected in [
        "PrivateNetwork=yes".into(),
        "PrivatePIDs=yes".into(),
        "PrivateDevices=yes".into(),
        "NoNewPrivileges=yes".into(),
        "ProtectHome=tmpfs".into(),
        "ProtectSystem=strict".into(),
        format!("TemporaryFileSystem={home}"),
        "TemporaryFileSystem=/run:ro".into(),
        "RemainAfterExit=yes".into(),
        "TimeoutStopSec=120".into(),
        "ManagedOOMPreference=avoid".into(),
        "StandardInput=null".into(),
        format!("StandardOutput=append:{}", log.display()),
        format!("StandardError=append:{}", log.display()),
        format!("WorkingDirectory={repo}/sub"),
        format!(
            "BindPaths={repo} {home}/.cache/claude-jail:{home}/.cache {home}/.local/share/extra"
        ),
        format!("BindReadOnlyPaths=/nix {repo}/.git {READ_ONLY_TAIL}"),
        format!("PATH={}:/store/python/bin", std::env::var("PATH").unwrap()),
        "PYTHONUNBUFFERED=1".into(),
        "JAIL_PASSED=passed".into(),
        "JAIL_SET=1".into(),
        "DOCKER_HOST=unix:///run/claude-docker/docker.sock".into(),
    ] {
        assert!(argv.contains(&expected), "no {expected} in {argv:?}");
    }

    assert!(!l.home.join(".claude").exists() && !l.home.join(".claude.json").exists());
}

#[test]
fn checks_its_mounts_and_waits_for_the_route_before_the_command() {
    let f = Fixture::new();

    assert_eq!(f.run(), (Some(0), String::new()));

    let l = &f.launch;
    let argv = l.run_argv();
    let (home, repo) = (l.home.display(), l.repo.display());
    let extra = l.home.join(".local/share/extra");
    let check = argv.iter().position(|arg| arg == "check").unwrap();

    assert_eq!(
        argv[check + 1..check + 10],
        [
            &format!("{}:{repo}", numbers(&l.repo)),
            &format!(
                "{}:{home}/.cache",
                numbers(&l.home.join(".cache/claude-jail"))
            ),
            &format!("{}:{repo}/.git", numbers(&l.repo.join(".git"))),
            &format!("{}:{}", numbers(&extra), extra.display()),
            "--",
            &l.base.join("wait-for-route").display().to_string(),
            "/store/bash",
            "-c",
            r#"trap "trap \"\" TERM; wait; exit 143" TERM; eval "$1""#,
        ]
    );
    assert_eq!(argv[check + 10..], ["bash", CMD]);
}

#[test]
fn attaches_the_network_without_the_ide_relay() {
    let f = Fixture::new();

    assert_eq!(f.run(), (Some(0), String::new()));

    let l = &f.launch;
    let exe = fs::canonicalize(CLAUDE_JAIL).unwrap().display().to_string();
    let rt = l.runtime.display();
    let net = l.read("net.argv");
    let net: Vec<&str> = net.lines().collect();

    assert_eq!(
        net,
        [
            "--user",
            "--scope",
            "--quiet",
            &format!("--unit=claude-net-{ID}"),
            &exe,
            "net",
            "--no-ide",
            &l.config_path().display().to_string(),
            &format!("{rt}/claude-net/claude-job-{ID}"),
            l.read("main.pid").trim(),
        ]
    );
    assert!(f.unit_calls().is_empty(), "{:?}", f.unit_calls());
    assert_eq!(l.helpers().len(), 1, "{:?}", l.helpers());
}

#[test]
fn gets_nothing_that_belongs_to_a_session() {
    let mut f = Fixture::new();
    let names = [
        "SSH_AUTH_SOCK",
        "CLAUDE_SSH_AGENT_MODE",
        "CLAUDE_SSH_FETCH_SOCK",
        "CLAUDE_SSH_KNOWN_HOSTS",
        "CLAUDE_HOST_EXEC_SOCK",
        "CLAUDE_GITHUB_MCP_SOCK",
        "CLAUDE_JAIL_UNIT",
        "ANTHROPIC_BASE_URL",
        "CLAUDE_GATEWAY_KEY_FILE",
        "CLAUDE_GATEWAY",
        "CLAUDE_PRESET",
        "CLAUDE_TASK_DIR",
        "CLAUDE_HANDOFF_FILE",
        "CLAUDE_BIND_RW",
        "TMUX",
    ];

    for name in names {
        f.launch.set(name, Some("/leak"));
    }

    f.launch.config["passEnv"] = serde_json::json!(names);
    f.launch.config["env"] = serde_json::json!({ "CLAUDE_PRESET": "/leak" });
    f.launch.config["gatewayDefault"] = serde_json::json!(true);
    f.launch.config["gatewayReport"] = serde_json::json!(true);
    f.launch.config["gh"] = serde_json::json!(true);
    f.launch.config["githubMcp"] = serde_json::json!(fake(&f.launch.base, "filter", FAKE_UNUSED));

    assert_eq!(f.run(), (Some(0), String::new()));

    let argv = f.launch.run_argv();
    let unset: Vec<&str> = property(&argv, "UnsetEnvironment").split(' ').collect();

    assert!(names.iter().all(|name| unset.contains(name)), "{unset:?}");
    assert!(!unset.contains(&"CLAUDE_GPU"));
    assert!(!argv.join("\n").contains("/leak"), "{argv:?}");
    assert!(
        !argv.iter().any(|arg| names
            .iter()
            .any(|name| arg.starts_with(&format!("{name}=")))),
        "{argv:?}"
    );
    assert!(!argv.join("\n").contains("host-run"), "{argv:?}");
    assert!(!argv.join("\n").contains("claude-gateway"), "{argv:?}");
    assert!(!argv.join("\n").contains("claude-gh"), "{argv:?}");
    assert!(!f.launch.read("cat.log").contains("claude-github"));
}

#[test]
fn leaves_out_the_memory_that_a_session_gets_as_an_extra_path() {
    for entry in [".claude-mem", ".claude-mem/data"] {
        let mut f = Fixture::new();
        let memory = f.launch.home.join(entry);

        f.launch.config["extraBindPaths"] = serde_json::json!([entry, ".local/share/extra"]);

        assert_eq!(f.run(), (Some(0), String::new()));

        let argv = f.launch.run_argv();

        assert!(!argv.join("\n").contains(".claude-mem"), "{argv:?}");
        assert!(property(&argv, "BindPaths").ends_with("/.local/share/extra"));
        assert!(!memory.exists());

        // The launch fixture's own systemd-run, which ends like a session.
        f.launch.config["systemdRun"] = serde_json::json!(f.launch.base.join("systemd-run"));
        fs::remove_dir_all(f.dir()).unwrap();

        assert_eq!(f.launch.run(), (Some(7), String::new()));
        assert!(
            property(&f.launch.run_argv(), "BindPaths")
                .contains(&format!(" {} ", memory.display()))
        );
    }
}

#[test]
fn a_git_file_is_read_only_and_a_root_without_git_has_no_bind_for_it() {
    for file in [true, false] {
        let mut f = Fixture::new();
        let git = f.launch.repo.join(".git");

        // Also for a file that came after the approval.
        f.record.git = false;
        fs::remove_dir_all(&git).unwrap();

        if file {
            fs::write(&git, "gitdir: /nonexistent\n").unwrap();
        }

        assert_eq!(f.run(), (Some(0), String::new()));

        let argv = f.launch.run_argv();
        let bound = if file {
            format!("/nix {} {READ_ONLY_TAIL}", git.display())
        } else {
            format!("/nix {READ_ONLY_TAIL}")
        };

        assert_eq!(property(&argv, "BindReadOnlyPaths"), bound);
        assert_eq!(git.exists(), file);
        assert_eq!(
            argv.iter()
                .any(|arg| arg.ends_with(&format!(":{}", git.display()))),
            file
        );
    }
}

#[test]
fn refuses_before_the_unit_starts() {
    type Case = (fn(&mut Fixture), fn(&Fixture) -> String);

    let cases: [Case; 10] = [
        (
            |f| f.record.ino += 1,
            |f| {
                format!(
                    "the root {:?} is not the directory the session was started in; it was \
                     replaced.",
                    f.launch.repo
                )
            },
        ),
        (
            |f| {
                let meta = fs::metadata(&f.launch.home).unwrap();

                f.record.root = f.launch.home.to_str().unwrap().into();
                (f.record.dev, f.record.ino) = (meta.dev(), meta.ino());
            },
            |_| "refusing to launch from HOME, since this would expose everything.".into(),
        ),
        (
            |f| f.record.cwd = f.launch.other.to_str().unwrap().into(),
            |f| {
                format!(
                    "the working directory {:?} is missing, not in {:?}, or reached through a \
                     symlink.",
                    f.launch.other, f.launch.repo
                )
            },
        ),
        (
            |f| f.record.gpu = true,
            |_| "CLAUDE_GPU is not what the job was approved with.".into(),
        ),
        (
            |f| f.launch.touch("down-claude-egress"),
            |_| "claude-egress is not active; the jail's egress would be unfiltered.".into(),
        ),
        (
            |f| fs::remove_file(f.launch.repo.join(".git/HEAD")).unwrap(),
            |f| {
                format!(
                    "{:?} is not a repository: it needs a HEAD and your ownership, or must be a \
                     gitdir file; repair or remove it.",
                    f.launch.repo.join(".git")
                )
            },
        ),
        (
            |f| fs::remove_dir_all(f.launch.repo.join(".git")).unwrap(),
            |_| "the repository's .git is gone since the approval.".into(),
        ),
        (
            |f| f.launch.config["extraBindPaths"] = serde_json::json!([".local/state/claude-job"]),
            |f| {
                let jobs = f.launch.home.join(job::ROOT);

                format!("refusing to bind {jobs:?}, since it is, contains or lies below {jobs:?}.")
            },
        ),
        (
            |f| f.record.name = "Not A Name".into(),
            |f| format!("the job in {}: invalid record", f.dir().display()),
        ),
        (
            |f| f.launch.touch("no-unit"),
            |_| {
                "the job's unit did not start: Failed to start transient service unit: no bus"
                    .into()
            },
        ),
    ];

    for (change, message) in cases {
        let mut f = Fixture::new();

        change(&mut f);
        f.assert_fails(&message(&f));
        assert!(!f.launch.base.join("main.pid").exists());
        assert!(!f.launch.base.join("net.argv").exists());
    }
}

#[test]
fn refuses_a_root_that_overlaps_a_reserved_path() {
    for (link, root, reserved) in [
        (None, ".local/state/claude-gh", ".local/state/claude-gh"),
        (
            None,
            ".local/state/claude-github",
            ".local/state/claude-github",
        ),
        (None, ".local/state/nix/x", ".local/state/nix"),
        (None, ".cache/x", ".cache"),
        (None, ".claude", ".claude"),
        (None, ".claude/skills", ".claude"),
        (None, ".claude-mem", ".claude-mem"),
        (None, ".claude-mem/logs", ".claude-mem"),
        (None, ".config", ".config/git"),
        (None, ".config/git", ".config/git"),
        (None, ".config/git/hooks", ".config/git"),
        (
            Some((".config/git", Target::Dir("dots/git"))),
            "dots",
            ".config/git",
        ),
        (
            Some((".config/git", Target::Dir("dots/git"))),
            "dots/git",
            ".config/git",
        ),
        (
            Some((".claude", Target::Dir("dots/claude"))),
            "dots",
            ".claude",
        ),
        (
            Some((".config/git/config", Target::File("dots/gitconfig"))),
            "dots",
            ".config/git/config",
        ),
        (
            Some((".config/git/config", Target::Missing("dots/gitconfig"))),
            "dots",
            ".config/git/config",
        ),
        (
            Some((".gitconfig", Target::File("dots/gitconfig"))),
            "dots",
            ".gitconfig",
        ),
        (
            Some((".gitconfig", Target::RelativeFile("dots/gitconfig"))),
            "dots",
            ".gitconfig",
        ),
    ] {
        let mut f = Fixture::new();
        let root = f.launch.home.join(root);

        fs::create_dir_all(&root).unwrap();

        if let Some((link, target)) = link {
            f.launch.link(link, target);
        }

        f.set_root(&root);
        f.assert_fails(&format!(
            "refusing to launch from {root:?}, since it is, contains or lies below {:?}.",
            f.launch.home.join(reserved)
        ));
        assert!(f.launch.run_argv().is_empty());
    }

    for root in [".config/other", ".claude-memory"] {
        let mut f = Fixture::new();
        let root = f.launch.home.join(root);

        fs::create_dir_all(&root).unwrap();
        f.set_root(&root);

        assert_eq!(f.run(), (Some(0), String::new()), "{root:?}");
    }
}

#[test]
fn refuses_a_root_that_holds_the_phrase_file() {
    let mut f = Fixture::new();
    let file = f.launch.repo.join("phrase");

    f.launch.config["unlockPhraseFile"] = serde_json::json!(file);
    f.assert_fails(&format!(
        "refusing to launch, since the jail gets {:?}, which holds the phrase file {file:?} or a \
         part of the way to it.",
        f.launch.repo
    ));
    assert!(!f.launch.base.join("main.pid").exists());
}

#[test]
fn refuses_a_root_that_holds_the_runtime_directory() {
    let mut f = Fixture::new();
    let runtime = f.launch.repo.join("run");

    f.launch.set("XDG_RUNTIME_DIR", runtime.to_str());
    f.assert_fails(&format!(
        "refusing to launch, since the jail gets {:?}, which is, contains or lies below the \
         runtime directory {runtime:?}.",
        f.launch.repo
    ));
    assert!(!f.launch.base.join("main.pid").exists());
}

#[test]
fn refuses_an_extra_path_that_holds_or_is_the_socket_of_the_github_server() {
    let sock = "run/claude-github-server.sock";

    for entry in ["run", sock] {
        let mut f = Fixture::new();
        let runtime = f.launch.home.join("run");
        let path = f.launch.home.join(entry);

        fs::create_dir(&runtime).unwrap();
        mknod(
            &f.launch.home.join(sock),
            SFlag::S_IFSOCK,
            Mode::S_IRUSR | Mode::S_IWUSR,
            0,
        )
        .unwrap();
        f.launch.set("XDG_RUNTIME_DIR", runtime.to_str());
        f.launch.config["extraBindPaths"] = serde_json::json!([entry]);
        f.assert_fails(&if entry == sock {
            format!(
                "extraBindPaths entry {path:?} is or passes through a symlink, is not a directory \
                 or cannot be created."
            )
        } else {
            format!(
                "refusing to launch, since the jail gets {path:?}, which is, contains or lies \
                 below the runtime directory {runtime:?}."
            )
        });
        assert!(f.launch.run_argv().is_empty());
    }
}

#[test]
fn a_job_that_ends_early_or_gets_no_network_is_stopped_and_reported() {
    let stopped = [
        format!("--user stop claude-job-{ID}.service"),
        format!("--user reset-failed claude-job-{ID}.service"),
    ];
    let mut f = Fixture::new();

    // A jail could have put a library there.
    f.launch.set("LD_LIBRARY_PATH", Some("/none"));
    f.launch.touch("ended");
    set_state(&f.launch, "failed", "failed", 1, 2);
    f.assert_fails(&format!(
        "the job ended before its command could start (exited 2): see journalctl --user -u \
         claude-job-{ID}"
    ));
    assert_eq!(f.unit_calls(), stopped);

    fs::write(
        f.dir().join(job::LOG),
        "first\nFatal: the jail's mount is not what the launcher checked\x1b\n\n",
    )
    .unwrap();
    f.assert_fails(
        "the job ended before its command could start (exited 2): Fatal: the jail's mount is not \
         what the launcher checked?",
    );
    assert!(!f.launch.base.join("net.argv").exists());

    let calls = f.launch.read("systemctl.log");

    for call in [
        "is-active ",
        "--user show -P MainPID ",
        "--user show --timestamp",
        "--user stop ",
    ] {
        assert!(calls.lines().any(|line| line.starts_with(call)), "{calls}");
    }
    assert_eq!(f.launch.read("ld.log"), "");

    let f = Fixture::new();

    fs::write(f.launch.base.join("net-exit"), "1").unwrap();
    f.assert_fails(
        "the job's network could not be attached; see journalctl --user -t claude-jail-net",
    );
    assert_eq!(f.unit_calls(), stopped);
}

#[test]
fn the_end_of_a_session_names_the_running_jobs_of_its_root() {
    let line = "Jobs of this repository still run: train. claude-attach follows their output; in \
                a session here, jail-job stop <name> ends one.\n";

    for (own, sub, expected) in [
        (true, "running", line),
        (true, "exited", ""),
        (false, "running", ""),
    ] {
        let Fixture { launch, mut record } = Fixture::new();

        // The launch fixture's own systemd-run, which ends like a session.
        let mut f = launch;

        f.config["systemdRun"] = serde_json::json!(f.base.join("systemd-run"));
        set_state(&f, "active", sub, 1, 0);

        if !own {
            record.root = f.other.to_str().unwrap().into();
        }

        write_record(&f.home, &record);

        assert_eq!(f.run(), (Some(7), String::new()));
        assert_eq!(f.read("stderr"), expected);

        f.set("CLAUDE_JAIL_TMUX", Some("1"));

        let (_, shown, _) = f.run_on_terminal();

        // From the last row of the terminal.
        assert_eq!(
            shown.ends_with(&format!("\x1b[999H\n{line}")),
            !expected.is_empty(),
            "{shown:?}"
        );
    }
}

// The pids of `pid` and all its descendants.
fn tree(pid: i32) -> Vec<i32> {
    let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"));

    [pid]
        .into_iter()
        .chain(
            children
                .unwrap_or_default()
                .split_whitespace()
                .flat_map(|child| tree(child.parse().unwrap())),
        )
        .collect()
}

#[test]
fn a_stop_lets_a_handler_finish_and_starts_no_further_command() {
    let f = Fixture::new();

    assert_eq!(f.run(), (Some(0), String::new()));

    let argv = f.launch.run_argv();
    let shell = argv.iter().position(|arg| arg == "/store/bash").unwrap();
    let options = &argv[shell + 1..argv.len() - 1];

    for (cmd, expected) in [
        (
            "echo $$; bash -c 'trap \"sleep 1; echo saved; exit 5\" TERM; echo up; while :; do \
             sleep 0.1; done'",
            "up\nsaved\n",
        ),
        ("echo $$; echo up; sleep 600", "up\n"),
        ("echo $$; echo up; sleep 600; echo next", "up\n"),
    ] {
        let isolated = !no_userns_mounts();
        let maps = identity_maps();
        let mut command = Command::new(bash());

        // The outer bash forks, and its first child is process 1 of the new namespace.
        command
            .args(["-c", "\"$@\"; exit $?", "outer"])
            .arg(bash())
            .args(options)
            .arg(cmd)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        if isolated {
            // SAFETY: `enter` only makes syscalls on data built before the fork.
            unsafe {
                command.pre_exec(move || {
                    enter(CloneFlags::CLONE_NEWUSER | CloneFlags::CLONE_NEWPID, &maps)
                });
            }
        }

        let mut outer = command.spawn().unwrap();
        let mut stdout = outer.stdout.take().unwrap();
        let mut shown = Vec::new();

        while !shown.ends_with(b"up\n") {
            let mut byte = [0];

            stdout.read_exact(&mut byte).unwrap();
            shown.push(byte[0]);
        }

        let outer_pid = outer.id() as i32;

        // `sleep` starts after the output above.
        assert!(wait_until(|| tree(outer_pid).len() > 2, WAIT));

        for pid in tree(outer_pid).into_iter().skip(1) {
            signal(pid, Signal::SIGTERM);
        }

        assert_eq!(exit(&mut outer).code(), Some(143), "{cmd}");
        stdout.read_to_end(&mut shown).unwrap();

        let shown = String::from_utf8(shown).unwrap();
        let (pid, shown) = shown.split_once('\n').unwrap();

        assert_eq!(pid == "1", isolated, "{cmd}");
        assert_eq!(shown, expected, "{cmd}");
    }
}
