//! `claude-jail job` starts an approved command as a unit of its own, which outlives the session
//! that asked for it, and the line that names such jobs when a session ends.

use std::collections::BTreeMap;
use std::io::{IsTerminal, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};

use host_service::job::{self, Record, Status};
use host_service::{open_regular, task};
use nix::unistd::Pid;

use crate::config::Config;
use crate::exit::{FATAL_IS_FAILURE, fail};
use crate::gpu::gpu_nodes;
use crate::held::hold;
use crate::jail::{Jail, TICK, main_pid};
use crate::launch::{require_egress, runtime_dir};
use crate::mounts::{Mounts, Purpose};
use crate::root::{refuse_bound_phrase, refuse_bound_runtime, refuse_root};

// The payload itself gives up when it has no route after 10 seconds.
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OUTPUT: u64 = 4096;

/// Runs the command in its first argument. Bash is process 1 of the job, so without the trap it
/// would ignore SIGTERM; with it a stop waits for the running program and starts no other one.
pub(crate) const SHELL: &str = r#"trap "trap \"\" TERM; wait; exit 143" TERM; eval "$1""#;

/// The part of a job that its unit's arguments hold.
pub(crate) struct Job {
    pub(crate) cmd: String,
    pub(crate) log: PathBuf,
}

pub(crate) fn main(config_path: &Path, dir: &Path) -> ! {
    FATAL_IS_FAILURE.store(true, Ordering::Relaxed);

    let config: Config =
        crate::config::load(config_path).unwrap_or_else(|e| fail(&format!("{e:#}")));
    let record =
        Record::read(dir).unwrap_or_else(|e| fail(&format!("the job in {}: {e}", dir.display())));
    let exe = env::current_exe().unwrap_or_else(|e| fail(&format!("own path: {e}")));
    let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
    let mounts = mounts(&config, &record, &home);
    let gpu = gpu_nodes();

    // The user approved the GPU as the record has it.
    if record.gpu == gpu.is_empty() {
        fail("CLAUDE_GPU is not what the job was approved with.");
    }

    require_egress(&config);

    let unit = job::unit(&record.id)
        .trim_end_matches(".service")
        .to_owned();
    let jail = Jail {
        config: &config,
        config_path: config_path.to_path_buf(),
        exe,
        home,
        cwd: record.cwd.into(),
        rt: runtime_dir().join("claude-net").join(&unit),
        id: record.id,
        unit,
        job: Some(Job {
            cmd: record.cmd,
            log: dir.join(job::LOG),
        }),
        path: env::var_os("PATH").unwrap_or_default(),
        pass_env: config.passed_env(),
        bind: mounts.bind,
        gpu,
        read_only: mounts.read_only,
        gateway_key: None,
        preset_env: &BTreeMap::new(),
        ssh_mode: String::new(),
        agent_sock: PathBuf::new(),
        fetch_sock: None,
        host_sock: PathBuf::new(),
        task_env: Vec::new(),
        held: mounts.held,
    };

    if let Err(e) = start(jail.systemd_run(&[])).and_then(|()| jail.attach(TIMEOUT)) {
        let service = format!("{}.service", jail.unit);

        // A failed unit stays loaded until it is reset; each call fails when the unit is gone already.
        for action in ["stop", "reset-failed"] {
            config.systemctl(&["--user", action, &service]);
        }

        fail(&e);
    }

    process::exit(0);
}

impl Jail<'_> {
    /// Attaches the network to a started job, and fails when the job ends before that or `timeout`
    /// passes.
    pub(crate) fn attach(&self, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        let pid = self.waiting_job(deadline)?;

        match host_service::wait(&mut self.net(pid), deadline, 0) {
            Some((status, _)) if status.success() => Ok(()),
            Some(_) => Err(
                "the job's network could not be attached; see journalctl --user -t claude-jail-net"
                    .into(),
            ),
            None => Err("attaching the job's network failed or took too long".into()),
        }
    }

    // The payload waits for the route only after `check` has passed every mount; until then the
    // launcher must hold the checked files, so that no other file can get their inode numbers.
    fn waiting_job(&self, deadline: Instant) -> Result<Pid, String> {
        let systemctl = &self.config.systemctl;

        loop {
            if let Some(pid) = main_pid(systemctl, &format!("{}.service", self.unit))
                .filter(|&pid| self.waits_for_route(pid))
            {
                return Ok(pid);
            }

            // A failed query says nothing about the job, so it is repeated.
            if let Ok(states) =
                job::states(Command::new(systemctl), &[&self.id], job::STATES_TIMEOUT)
                && let [Status { state, .. }] = states[..]
                && !state.runs()
            {
                return Err(format!(
                    "the job ended before its command could start ({state}): {}",
                    self.last_output()
                ));
            }

            if Instant::now() > deadline {
                return Err("the job did not get ready for its network in time".into());
            }

            thread::sleep(TICK);
        }
    }

    // The script is the program or, with an interpreter, its first argument; `check` names it later.
    fn waits_for_route(&self, pid: Pid) -> bool {
        fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|cmdline| {
            cmdline
                .split(|&b| b == 0)
                .take(2)
                .any(|arg| arg == self.config.wait_for_route.as_bytes())
        })
    }

    // Only `check` and the wait for the route have written to the log yet, a few short lines.
    fn last_output(&self) -> String {
        let mut log = Vec::new();

        if let Some(job) = &self.job
            && let Ok(file) = open_regular(&job.log)
        {
            // An empty text falls back to the journal below.
            let _ = file.take(MAX_OUTPUT).read_to_end(&mut log);
        }

        job::clean(log.trim_ascii_end()).lines().last().map_or_else(
            || format!("see journalctl --user -u {}", self.unit),
            str::to_owned,
        )
    }
}

fn mounts(config: &Config, record: &Record, home: &Path) -> Mounts {
    let (root, cwd) = (Path::new(&record.root), Path::new(&record.cwd));
    let task_root = fs::canonicalize(home.join(task::ROOT)).ok();
    let Some(file) = hold(root).filter(|file| {
        file.metadata()
            .is_ok_and(|meta| meta.is_dir() && (meta.dev(), meta.ino()) == (record.dev, record.ino))
    }) else {
        fail(&format!(
            "the root {root:?} is not the directory the session was started in; it was replaced."
        ));
    };

    refuse_root(config, Purpose::Job, "", root, home, task_root.as_deref());

    if !cwd.starts_with(root) || hold(cwd).is_none() {
        fail(&format!(
            "the working directory {cwd:?} is missing, not in {root:?}, or reached through a \
             symlink."
        ));
    }

    let mounts = Mounts::job(config, home, (root, file), record.git, task_root.as_deref());

    refuse_bound_phrase(config, home, &mounts.bind, &mounts.read_only);
    refuse_bound_runtime(&runtime_dir(), &mounts);

    mounts
}

fn start(mut run: Command) -> Result<(), String> {
    let program = run.get_program().to_string_lossy().into_owned();
    let output = run
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{program}: {e}"))?;

    if output.status.success() {
        return Ok(());
    }

    let message = String::from_utf8_lossy(&output.stderr);
    let message = message.lines().rfind(|line| !line.trim().is_empty());

    Err(format!(
        "the job's unit did not start: {}",
        message.map_or_else(|| output.status.to_string(), str::to_owned)
    ))
}

/// Names the jobs of `root` that still run, on stderr, since stdout may be a pipe that takes
/// claude's output.
pub(crate) fn name_running(config: &Config, home: &Path, root: &Path) {
    let line = match running(config, home, root) {
        Ok(names) if names.is_empty() => return,
        Ok(names) => format!(
            "Jobs of this repository still run: {}. claude-attach follows their output; in a \
             session here, jail-job stop <name> ends one.",
            names.join(", ")
        ),
        Err(e) => {
            format!("claude-jail: cannot tell whether jobs of this repository still run: {e}")
        }
    };

    if !io::stderr().is_terminal() {
        eprintln!("{line}");

        return;
    }

    // The end of the tmux session scrolls the screen, so only its last lines are sure to stay on
    // it, and tmux may still have to redraw after a full-screen claude.
    eprintln!("\x1b[999H\n{line}");
    thread::sleep(TICK);
}

fn running(config: &Config, home: &Path, root: &Path) -> io::Result<Vec<String>> {
    let records: Vec<Record> = job::records(home)?
        .into_iter()
        .filter(|record| Path::new(&record.root) == root)
        .collect();
    let ids: Vec<&str> = records.iter().map(|record| record.id.as_str()).collect();
    let states = job::states(Command::new(&config.systemctl), &ids, job::STATES_TIMEOUT)?;

    Ok(records
        .iter()
        .zip(states)
        .filter(|(_, status)| status.state.runs())
        .map(|(record, _)| record.name.clone())
        .collect())
}
