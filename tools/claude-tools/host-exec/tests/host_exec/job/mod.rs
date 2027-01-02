//! Jobs as `jail-job` asks for them, with a fake launcher and `systemctl`.

mod ahead;
mod start;
mod stored;

use std::fs::{self, File, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, SystemTime};

use host_service::job::{self, Record};
use serde_json::{Value, json};
use test_support::unique;

use crate::fixture::{Broker, REASON, finished};

const JAIL_JOB: &str = env!("CARGO_BIN_EXE_jail-job");
pub(super) const DAY: Duration = Duration::from_secs(24 * 60 * 60);

impl Broker {
    pub(super) fn file(&self, name: &str) -> PathBuf {
        self.root.with_file_name(name)
    }

    pub(super) fn home(&self) -> PathBuf {
        self.file("home")
    }

    pub(super) fn jail_job(&self, args: &[&str]) -> Command {
        let mut command = Command::new(JAIL_JOB);

        command
            .args(args)
            .current_dir(&self.root)
            .env("CLAUDE_HOST_EXEC_SOCK", &self.sock);

        command
    }

    pub(super) fn job(&self, args: &[&str]) -> (i32, String, String) {
        finished(self.jail_job(args).output().unwrap())
    }

    pub(super) fn start_job(&self, name: &str) -> (i32, String, String) {
        self.job(&[
            "start",
            "--name",
            name,
            "--reason",
            REASON,
            "python train.py",
        ])
    }

    pub(super) fn records(&self) -> Vec<Record> {
        job::records(&self.home()).unwrap()
    }

    /// Adds a job of `root` with this name and log that started `age` ago, its unit in `state`.
    pub(super) fn add(
        &self,
        name: &str,
        root: &str,
        state: &str,
        log: &[u8],
        age: Duration,
    ) -> String {
        let started = (SystemTime::now() - age)
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let id = format!("{started}-{}", unique("").rsplit('-').next().unwrap());
        let dir = job::dir(&self.home(), &id);
        let record = Record {
            id: id.clone(),
            name: name.into(),
            root: root.into(),
            dev: 1,
            ino: 1,
            git: true,
            cwd: root.into(),
            cmd: "true".into(),
            reason: REASON.into(),
            gpu: false,
            started,
        };

        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(dir.parent().unwrap(), Permissions::from_mode(0o700)).unwrap();
        fs::write(dir.join(job::RECORD), serde_json::to_vec(&record).unwrap()).unwrap();
        fs::set_permissions(dir.join(job::RECORD), Permissions::from_mode(0o600)).unwrap();
        fs::write(dir.join(job::LOG), log).unwrap();
        self.set_state(&id, state);
        self.date(&id, age);
        id
    }

    pub(super) fn set_state(&self, id: &str, state: &str) {
        fs::write(self.file(&job::unit(id)), state).unwrap();
    }

    pub(super) fn date(&self, id: &str, age: Duration) {
        let dir = job::dir(&self.home(), id);

        for path in [dir.join(job::LOG), dir] {
            if let Ok(file) = File::open(path) {
                file.set_modified(SystemTime::now() - age).unwrap();
            }
        }
    }

    pub(super) fn systemctl_calls(&self) -> String {
        fs::read_to_string(self.file("systemctl.argv")).unwrap_or_default()
    }

    pub(super) fn launched(&self) -> bool {
        self.file("launcher.argv").exists()
    }
}

pub(super) fn start(name: &str, cmd: &str, cwd: &str, reason: &str) -> Value {
    json!({ "job": "start", "name": name, "cmd": cmd, "cwd": cwd, "reason": reason })
}

/// The line that `jail-job` would send for `request`, with its key first.
pub(super) fn job_line(mut request: Value) -> Vec<u8> {
    let job = request.as_object_mut().unwrap().remove("job").unwrap();
    let rest = request.to_string();
    let comma = if rest == "{}" { "" } else { "," };

    format!("{{\"job\":{job}{comma}{}\n", &rest[1..]).into_bytes()
}

/// The longest name, command, working directory and reason a job may have, of characters that JSON
/// doubles; the command begins with a row that looks like the prompt's own.
pub(super) fn longest(b: &Broker) -> [String; 4] {
    let cmd = format!("{:71}: {}", "GPU: no", "\\".repeat(927));
    let parent = b.path(&"\\".repeat(100));
    let cwd = format!("{parent}/{}", "\\".repeat(299 - parent.len()));

    fs::create_dir_all(&cwd).unwrap();

    ["n".repeat(32), cmd, cwd, "\\".repeat(120)]
}

pub(super) const RUNNING: &str = "active running 0 0";
pub(super) const ENDED: &str = "active exited 1 0";
