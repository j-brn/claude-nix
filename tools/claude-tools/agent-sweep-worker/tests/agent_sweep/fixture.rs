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

const DAYS: (&str, &str) = ("AGENT_SWEEP_CARGO_DAYS", "1");
const TIMEOUT_SECS: u64 = 120;

const FAKE_CARGO: &str = r#"#!/bin/sh
printf '%s|%s|%s|%s\n' "$*" "$CARGO_NET_OFFLINE" "${RUSTC_WRAPPER-unset}" "${CARGO_BUILD_RUSTC_WRAPPER-unset}" >> '@base@/cargo.log'
for lock in "$4/target/debug/.cargo-lock" "$4/target/debug/.cargo-build-lock"; do
    [ -e "$lock" ] && { flock -n "$lock" true; echo "$?" >> '@base@/lock.log'; }
done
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

    pub(crate) fn main_checkout() -> Option<Self> {
        let f = Self::new()?;

        cargo_target(&f.repo);

        Some(f)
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
            .env("XDG_RUNTIME_DIR", self.base.join("run"))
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

        if !wait_until(|| child.try_wait().unwrap().is_some(), TIMEOUT_SECS) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("{command:?} did not finish within {TIMEOUT_SECS} s");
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

    pub(crate) fn backdate_target(&self) {
        self.backdate(&self.repo.join("target"));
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

    /// Sweeps with a limit that makes cargo output old when it was backdated.
    pub(crate) fn sweep_old_output(&self, args: &[&str], scan: &[&str]) -> Run {
        let args = [args, &[self.root.to_str().unwrap()]].concat();
        let run = self.sweep_env(&[DAYS], &args, scan);

        assert!(run.status.success(), "sweep failed: {}", run.stderr);

        run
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

pub(crate) fn cargo_target(project: &Path) -> PathBuf {
    let target = project.join("target");

    fs::create_dir_all(&target).unwrap();
    fs::write(project.join("Cargo.toml"), "").unwrap();
    fs::write(target.join("CACHEDIR.TAG"), "").unwrap();

    target
}

pub(crate) fn cargo_profile_dir(dir: &Path) {
    fs::create_dir_all(dir.join(".fingerprint")).unwrap();
    fs::write(dir.join(".fingerprint/marker"), "x\n").unwrap();
    fs::write(dir.join("binary"), "x\n").unwrap();
}

// A build unit as cargo 1.100 and later write it; `deps` are the hashes of other units.
pub(crate) fn cargo_unit(profile: &Path, name: &str, hash: u64, deps: &[u64]) -> PathBuf {
    let unit = profile.join(format!("build/{name}/{hash:016x}"));

    fs::create_dir_all(unit.join("fingerprint")).unwrap();
    fs::create_dir_all(unit.join("out")).unwrap();
    fs::write(profile.join(".cargo-lock"), "").unwrap();
    fs::write(profile.join(".cargo-build-lock"), "").unwrap();
    fs::write(unit.join("out/artifact"), "x\n").unwrap();
    add_fingerprint(&unit, "lib", hash, deps);

    unit
}

pub(crate) fn add_fingerprint(unit: &Path, name: &str, hash: u64, deps: &[u64]) {
    let file = unit.join("fingerprint").join(name);
    let deps: Vec<String> = deps
        .iter()
        .map(|dep| format!(r#"[1,"dep",false,{dep}]"#))
        .collect();

    fs::write(&file, format!("{:016x}", hash.swap_bytes())).unwrap();
    fs::write(
        file.with_extension("json"),
        format!(r#"{{"rustc":1,"deps":[{}]}}"#, deps.join(",")),
    )
    .unwrap();
}

pub(crate) fn set_mode(paths: &[PathBuf], mode: u32) {
    for path in paths {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
}

/// Makes 16 directories in `dir` that hold a file each. A removal in directory order likely meets
/// one of them before any other given name, and stops there once they are read-only.
pub(crate) fn stuck_dirs(dir: &Path) -> Vec<PathBuf> {
    let stuck: Vec<PathBuf> = (0..16).map(|n| dir.join(format!("stuck{n}"))).collect();

    for dir in &stuck {
        fs::create_dir(dir).unwrap();
        fs::write(dir.join("file"), "x\n").unwrap();
    }

    stuck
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
