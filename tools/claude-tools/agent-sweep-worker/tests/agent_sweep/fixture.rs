use std::ffi::CStr;
use std::fs::File;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::OnceLock;
use std::{env, fs};

use nix::fcntl::{OFlag, open};
use nix::libc;
use nix::mount::{MsFlags, mount};
use nix::sched::{CloneFlags, unshare};
use nix::sys::stat::Mode;
use nix::unistd::{getegid, geteuid, write};
use test_support::{install_executable, unique, wait_until};

pub(crate) const WORKER: &str = env!("CARGO_BIN_EXE_agent-sweep-worker");
pub(crate) const SCAN_DONE: &str = "agent-sweep: scan complete";
pub(crate) const IDLE_SCAN: [&str; 2] = ["/nonexistent", SCAN_DONE];
pub(crate) const SETTINGS: [(&str, &str); 3] = [
    ("AGENT_SWEEP_IDLE_HOURS", "24"),
    ("AGENT_SWEEP_CARGO_DAYS", "7"),
    (
        "AGENT_SWEEP_BRANCHES",
        "refs/remotes/origin/HEAD:refs/heads/main:refs/heads/master",
    ),
];

const FAKE_CARGO: &str = r#"#!/bin/sh
printf '%s|%s|%s|%s\n' "$*" "$CARGO_NET_OFFLINE" "${RUSTC_WRAPPER-unset}" "${CARGO_BUILD_RUSTC_WRAPPER-unset}" >> '@base@/cargo.log'
touch "$4/target/swept"
touch "$4/escaped" 2>/dev/null
true
"#;

pub(crate) struct Run {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

pub(crate) struct Fixture {
    pub(crate) base: PathBuf,
    pub(crate) root: PathBuf,
    pub(crate) repo: PathBuf,
}

impl Fixture {
    pub(crate) fn new() -> Option<Self> {
        (!no_userns_mounts()).then(Self::without_namespaces)
    }

    pub(crate) fn without_namespaces() -> Self {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(unique("agent-sweep"));
        let root = base.join("home/Code");
        let repo = root.join("repo");
        let cargo = base.join("bin/cargo-sweep");

        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(base.join("bin")).unwrap();
        install_executable(
            &cargo,
            &FAKE_CARGO.replace("@base@", &base.to_string_lossy()),
        );

        let f = Self { base, root, repo };

        f.git(&f.repo, &["init", "-q", "-b", "main"]);
        fs::write(f.repo.join("README"), "one\n").unwrap();
        fs::write(f.repo.join(".gitignore"), ".env\n").unwrap();
        f.git(&f.repo, &["add", "README", ".gitignore"]);
        f.git(&f.repo, &["commit", "-q", "-m", "init"]);

        f
    }

    pub(crate) fn command(&self, program: &str) -> Command {
        let path = env::join_paths(
            [self.base.join("bin")]
                .into_iter()
                .chain(env::split_paths(&env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let mut command = Command::new(program);

        command
            .env("PATH", path)
            .env("HOME", self.base.join("home"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com");

        command
    }

    pub(crate) fn run(&self, command: &mut Command, input: &[u8]) -> Run {
        let out = self.base.join("stdout");
        let err = self.base.join("stderr");
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(File::create(&out).unwrap())
            .stderr(File::create(&err).unwrap())
            .spawn()
            .unwrap();
        // The worker may exit before it reads the scan, and the input fits in the pipe.
        let _ = child.stdin.take().unwrap().write_all(input);

        if !wait_until(|| child.try_wait().unwrap().is_some(), 60) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("{command:?} did not finish within 60 s");
        }

        let status = child.wait().unwrap();

        Run {
            status,
            stdout: fs::read_to_string(&out).unwrap(),
            stderr: fs::read_to_string(&err).unwrap(),
        }
    }

    pub(crate) fn git(&self, dir: &Path, args: &[&str]) -> String {
        let output = self
            .command("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        String::from_utf8(output.stdout).unwrap()
    }

    pub(crate) fn worktree(&self, path: &Path) {
        let branch = path.file_name().unwrap().to_str().unwrap();

        self.git(
            &self.repo,
            &[
                "worktree",
                "add",
                "-q",
                path.to_str().unwrap(),
                "-b",
                branch,
            ],
        );
    }

    pub(crate) fn backdate(&self, path: &Path) {
        let run = self.run(
            Command::new("find").arg(path).args([
                "-exec",
                "touch",
                "-h",
                "-d",
                "2 days ago",
                "{}",
                "+",
            ]),
            b"",
        );

        assert!(run.status.success(), "backdate: {}", run.stderr);
    }

    pub(crate) fn sweep(&self, args: &[&str], scan: &[&str]) -> Run {
        self.sweep_env(&[], args, scan)
    }

    pub(crate) fn sweep_env(&self, env: &[(&str, &str)], args: &[&str], scan: &[&str]) -> Run {
        let input: Vec<u8> = scan
            .iter()
            .flat_map(|item| format!("{item}\0").into_bytes())
            .collect();

        self.run(
            self.command(WORKER)
                .envs(SETTINGS)
                .envs(env.iter().copied())
                .args(args),
            &input,
        )
    }

    pub(crate) fn sweep_idle_with(&self, name: &str, value: &str) -> String {
        let run = self.sweep_env(&[(name, value)], &[self.root.to_str().unwrap()], &IDLE_SCAN);

        assert!(run.status.success(), "sweep failed: {}", run.stderr);

        run.stdout
    }

    pub(crate) fn sweep_with(&self, scan: &[&str]) -> String {
        let run = self.sweep(&[self.root.to_str().unwrap()], scan);

        assert!(run.status.success(), "sweep failed: {}", run.stderr);

        run.stdout
    }

    pub(crate) fn sweep_idle(&self) -> String {
        self.sweep_with(&IDLE_SCAN)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        unlock(&self.base);
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn unlock(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };

    if meta.is_dir() {
        let _ = fs::set_permissions(
            path,
            fs::Permissions::from_mode(meta.permissions().mode() | 0o700),
        );

        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            unlock(&entry.path());
        }
    }
}

pub(crate) fn cargo_profile_dir(dir: &Path) {
    fs::create_dir_all(dir.join(".fingerprint")).unwrap();
    fs::write(dir.join(".fingerprint/marker"), "x\n").unwrap();
    fs::write(dir.join("binary"), "x\n").unwrap();
}

pub(crate) fn real(path: &Path) -> String {
    fs::canonicalize(path).unwrap().to_str().unwrap().to_owned()
}

// The worker runs every probe in a user and mount namespace, so where the kernel refuses
// mounts there (as on CI) the probes fail closed and the sweep does nothing.
pub(crate) fn no_userns_mounts() -> bool {
    static NO_USERNS_MOUNTS: OnceLock<bool> = OnceLock::new();

    *NO_USERNS_MOUNTS.get_or_init(|| {
        let maps = [
            (c"/proc/self/setgroups", "deny".to_owned()),
            (c"/proc/self/uid_map", format!("{0} {0} 1", geteuid())),
            (c"/proc/self/gid_map", format!("{0} {0} 1", getegid())),
        ];
        let mut command = Command::new("true");

        // SAFETY: the closure only makes syscalls on data built before the fork.
        unsafe {
            command.pre_exec(move || {
                unshare(CloneFlags::CLONE_NEWUSER | CloneFlags::CLONE_NEWNS)?;

                for (path, map) in &maps {
                    let fd = open(*path, OFlag::O_WRONLY | OFlag::O_CLOEXEC, Mode::empty())?;

                    write(fd, map.as_bytes())?;
                }

                mount(
                    Some(c"/"),
                    c"/",
                    None::<&CStr>,
                    MsFlags::MS_BIND | MsFlags::MS_REC,
                    None::<&CStr>,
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
