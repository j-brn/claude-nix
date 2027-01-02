//! The jobs of the broker's repository: what `jail-job` asks for, the prompt, the launch and the
//! end of a job.

use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, mem, process, thread};

use clap::Args;
use host_service::job::{self, Record, State, Status};
use host_service::{gone, json_string, open_held, task, wait, without_ld, wrap_words};
use serde::Deserialize;

mod store;

use store::{remove_dir, unreadable};

use crate::broker::{Broker, Client};
use crate::request::{HostCommand, JobRequest, Refusal, WRAP, wrap};
use crate::writable::{Writable, belongs_to_session};

// Longer than the 120 s a unit gets to stop, which a launcher that fails late may wait for.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_LAUNCHER_OUTPUT: usize = 64 * 1024;
const STARTING: &str = "a job is just being started; try again";

/// The programs that start and stop jobs.
#[derive(Args)]
pub(crate) struct Programs {
    /// The claude-jail executable, whose `job` mode starts a job.
    #[arg(long)]
    launcher: PathBuf,
    /// The launcher's configuration.
    #[arg(long)]
    config: PathBuf,
    #[arg(long)]
    systemctl: PathBuf,
}

/// The part of the launcher's configuration that says what a job gets.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    extra_bind_paths: Vec<String>,
    pass_env: Vec<String>,
}

/// What became of a request to stop a job.
enum Stop {
    Asked { id: String },
    Ended(State),
}

/// The jobs of one repository, and what the broker needs to start one.
pub(crate) struct Jobs {
    programs: Programs,
    home: PathBuf,
    root: PathBuf,
    // Open from the start, so that no other directory can get its inode number.
    held: File,
    gpu: bool,
    // What a job can write to.
    writable: Writable,
    // The broker's environment without what names a path that the session can write to.
    safe_env: Vec<(OsString, OsString)>,
    pass_env: Vec<String>,
}

impl Jobs {
    pub(crate) fn new(
        programs: Programs,
        root: &Path,
        safe_env: Vec<(OsString, OsString)>,
    ) -> io::Result<Self> {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .ok_or_else(|| io::Error::other("HOME is not an absolute path"))?;
        let config: Config = serde_json::from_slice(&fs::read(&programs.config)?)?;
        let writable: Vec<PathBuf> = [root.to_path_buf(), home.join(".cache/claude-jail")]
            .into_iter()
            .chain(
                config
                    .extra_bind_paths
                    .iter()
                    .filter(|entry| job::gets_extra(entry))
                    .map(|entry| home.join(entry)),
            )
            .collect();

        Ok(Self {
            programs,
            root: root.to_path_buf(),
            held: open_held(root)?.0,
            gpu: env::var_os(task::ENV_GPU).is_some_and(|gpu| gpu == "1"),
            writable: Writable::new(&writable),
            home,
            safe_env,
            pass_env: config.pass_env,
        })
    }

    /// Whether the repository has a `.git`.
    pub(crate) fn has_git(&self) -> bool {
        self.root.join(".git").symlink_metadata().is_ok()
    }

    /// The question whether `unit`'s session may start the job `name` in the directory `real`; `git`
    /// is whether the repository has a `.git`.
    fn question(
        &self,
        unit: &str,
        name: &str,
        real: &str,
        git: bool,
        command: &HostCommand,
    ) -> String {
        let (warning, rights) = self.rights(git);
        let sentence =
            format!("Claude jail {unit} asks to start a job that outlives the session.{warning}");

        format!(
            "{}\n\n{}\n\n{}\n\nUnchecked reason from the session:\n{}\n\n{rights}",
            wrap_words(&sentence, WRAP),
            wrap(&command.cmd),
            self.place(name, real),
            wrap(&command.reason)
        )
    }

    /// The warning when the repository has no `.git`, which `git` says, and what a job can write to.
    pub(crate) fn rights(&self, git: bool) -> (&'static str, String) {
        // The launcher mounts a .git read-only, but cannot keep the job from creating one.
        let (warning, rights) = if git {
            (
                "",
                "The job has the network and docker, and can write to these paths, except the \
                 repository's .git:",
            )
        } else {
            (
                " The directory has no .git, and the job can create one, which git on the host \
                 would follow.",
                "The job has the network and docker, and can write to these paths:",
            )
        };

        (warning, self.writable.list_after(rights))
    }

    /// Where the job `name` in the directory `real` runs, and whether it gets the GPU.
    pub(crate) fn place(&self, name: &str, real: &str) -> String {
        let dir = Path::new(real)
            .strip_prefix(&self.root)
            .ok()
            .and_then(Path::to_str)
            .filter(|dir| !dir.is_empty())
            .unwrap_or(".");

        format!(
            "Job:\n{}\nRepository:\n{}\nDirectory in the repository:\n{}\nGPU: {}",
            wrap(name),
            wrap(&self.root.to_string_lossy()),
            wrap(dir),
            if self.gpu { "yes" } else { "no" }
        )
    }

    /// Starts the approved job and returns its id once it runs with its network.
    fn start(
        &self,
        client: Client,
        name: &str,
        real: String,
        git: bool,
        command: HostCommand,
    ) -> Result<String, String> {
        let _lock = self.wait_for_lock()?;

        // Another broker can hold the lock for a whole launch.
        if gone(client.conn) {
            return Err("client left before the launch".into());
        }

        self.prune();
        // Another session may have started the same name while the prompt was open.
        self.check_free(name)?;

        let id = self
            .record(name, real, git, command)
            .map_err(|e| format!("the job's record cannot be written: {e}"))?;

        self.launch(&id)
            .map_err(|message| format!("the job did not start: {message}"))?;

        Ok(id)
    }

    /// Creates the directory of a new job with its record and an empty log, and returns its id.
    fn record(
        &self,
        name: &str,
        real: String,
        git: bool,
        command: HostCommand,
    ) -> io::Result<String> {
        let (started, id, dir) = loop {
            let started = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_secs();
            let id = format!("{started}-{}", process::id());
            let dir = job::dir(&self.home, &id);

            match DirBuilder::new().mode(0o700).create(&dir) {
                // This broker started a job in the same second.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    thread::sleep(Duration::from_millis(200));
                }
                created => {
                    created?;
                    break (started, id, dir);
                }
            }
        };
        let write = || {
            let held = self.held.metadata()?;
            let record = Record {
                id: id.clone(),
                name: name.into(),
                root: self.root.to_string_lossy().into_owned(),
                dev: held.dev(),
                ino: held.ino(),
                git,
                cwd: real,
                cmd: command.cmd,
                reason: command.reason,
                gpu: self.gpu,
                started,
            };
            let part = dir.join("record.json.part");

            create_private(&dir.join(job::LOG))?;
            create_private(&part)?.write_all(&serde_json::to_vec(&record)?)?;
            fs::rename(part, dir.join(job::RECORD))
        };

        if let Err(e) = write() {
            remove_dir(&dir);
            return Err(e);
        }

        Ok(id)
    }

    /// The variables that the launcher passes on to the job, which are the session's own values even
    /// where the jail can write to what they name.
    fn passed_env(&self) -> impl Iterator<Item = (&str, OsString)> {
        ["PATH"]
            .into_iter()
            .chain(self.pass_env.iter().map(String::as_str))
            .filter(|name| !belongs_to_session(OsStr::new(name)))
            .filter_map(|name| Some((name, env::var_os(name)?)))
    }

    /// Runs the launcher for the job `id`. When it fails, the job is removed, or only told to stop
    /// while its command may still run.
    fn launch(&self, id: &str) -> Result<(), String> {
        let Programs {
            launcher, config, ..
        } = &self.programs;
        let mut command = Command::new(launcher);

        // Not in the broker's process group, to which a closing terminal sends SIGHUP.
        command
            .arg("job")
            .arg(config)
            .arg(job::dir(&self.home, id))
            .env_clear()
            .envs(self.safe_env.iter().cloned())
            .envs(self.passed_env())
            .current_dir("/")
            .process_group(0);
        // `safe_env` does not know the paths that the jails of other repositories can write to.
        without_ld(&mut command);

        // `wait` returns stdout only, and the launcher reports its error on stderr.
        // SAFETY: the closure runs between fork and exec and only calls dup2.
        unsafe {
            command.pre_exec(|| {
                if libc::dup2(1, 2) < 0 {
                    return Err(io::Error::last_os_error());
                }

                Ok(())
            });
        }

        let deadline = Instant::now() + LAUNCH_TIMEOUT;
        let ended = wait(&mut command, deadline, MAX_LAUNCHER_OUTPUT);
        let message = match ended {
            Some((status, _)) if status.success() => return Ok(()),
            Some((status, out)) => job::clean(&out)
                .lines()
                .rfind(|line| !line.trim().is_empty())
                .map_or_else(|| format!("the launcher failed with {status}"), Into::into),
            None => "the launcher could not run or did not finish in time".into(),
        };

        // What a launcher killed at the deadline has called may still start the unit.
        match self.statuses(&[id]).as_deref() {
            Ok([status]) if !status.state.runs() && Instant::now() < deadline => {
                self.remove(&[id]);
                Err(message)
            }
            _ => {
                let fate = if self.systemctl(&["stop", "--no-block"], &[id]) {
                    "was told to stop"
                } else {
                    "could not be stopped and may still run"
                };

                Err(format!("{message}; it {fate}, see jail-job list"))
            }
        }
    }

    fn list(&self) -> Result<String, String> {
        // Another broker can hold the lock for a whole launch; a later call prunes then.
        if let Ok(_lock) = self.lock() {
            self.prune();
        }

        let records = self.records().map_err(unreadable)?;
        let states = self.states(&records).map_err(unreadable)?;

        if records.is_empty() {
            return Ok("this repository has no jobs\n".into());
        }

        let mut starting = records
            .first()
            .zip(states.first())
            .is_some_and(|(record, status)| self.starting(record, status.state));

        Ok(records
            .iter()
            .zip(states)
            .map(|(record, status)| {
                // Only the newest job can be the one that a launch is about.
                let state = if mem::take(&mut starting) {
                    "starting".into()
                } else {
                    status.state.to_string()
                };
                let time = record.run_time(&self.home, status);
                let gpu = if record.gpu { "GPU" } else { "" };
                // `State` writes past a width, so it becomes a string first.
                let row = format!("{:<32}  {:<19}  {time:<4}  {gpu}", record.name, state);

                format!("{}\n", row.trim_end())
            })
            .collect())
    }

    // A launch holds the lock, and its unit is not known from the start. The lock can also be held for
    // another job, so an old record does not count.
    fn starting(&self, record: &Record, state: State) -> bool {
        let started = UNIX_EPOCH.checked_add(Duration::from_secs(record.started));

        state == State::Unknown
            && started
                .and_then(|started| started.elapsed().ok())
                .is_some_and(|age| age < LAUNCH_TIMEOUT)
            && self.lock().is_err()
    }

    /// Tells the newest job `name` to stop unless it has ended.
    fn stop(&self, name: &str) -> Result<Stop, String> {
        let record = self.newest(name)?;

        match self.statuses(&[&record.id]).map_err(unreadable)?.as_slice() {
            [status] if self.starting(&record, status.state) => Err(STARTING.into()),
            [Status { state, .. }] if !state.runs() => Ok(Stop::Ended(*state)),
            _ if self.systemctl(&["stop", "--no-block"], &[&record.id]) => {
                Ok(Stop::Asked { id: record.id })
            }
            _ => Err("systemctl could not stop the job".into()),
        }
    }
}

impl Broker {
    /// Answers `request`; the caller has refused a start while a prompt is open.
    pub(crate) fn answer_job(&self, client: Client, request: JobRequest) {
        if self.meta.is_some() {
            return self.refuse_meta_job(client);
        }

        let name = match &request {
            JobRequest::List {} => None,
            JobRequest::Start { name, .. }
            | JobRequest::Logs { name, .. }
            | JobRequest::Stop { name } => Some(name),
        };

        if name.is_some_and(|name| !task::is_name(name.as_bytes())) {
            return self.invalid(client, Refusal::Name, "");
        }

        let answer = match request {
            JobRequest::Start {
                name,
                cmd,
                cwd,
                reason,
            } => return self.start_job(client, &name, HostCommand { cmd, cwd, reason }),
            JobRequest::List {} => self.jobs.list(),
            JobRequest::Logs { name, lines } => self.jobs.logs(&name, lines),
            JobRequest::Stop { name } => self.jobs.stop(&name).map(|stopped| match stopped {
                Stop::Asked { id } => {
                    self.note("job-stop", &format!("job={name} id={id}"));
                    "stopping\n".into()
                }
                Stop::Ended(state) => format!("{name} no longer runs: {state}\n"),
            }),
        };

        match answer {
            Ok(text) => self.succeed(client, &text),
            Err(message) => self.reply(client, &message),
        }
    }

    pub(crate) fn refuse_meta_job(&self, client: Client) {
        self.note("refused", "reason=meta-job");
        self.reply(client, "the meta orchestrator of a task has no jobs");
    }

    fn start_job(&self, client: Client, name: &str, command: HostCommand) {
        let Some((_, real)) = self.check(client, &command.cmd, &command.cwd, &command.reason)
        else {
            return;
        };

        if let Err(message) = self.jobs.check_free(name) {
            return self.fail_job(client, name, &message);
        }

        // One look for the question and the record, since the session can change it meanwhile.
        let git = self.jobs.has_git();
        let question = self.jobs.question(&self.unit, name, &real, git, &command);
        let subject = format!("job={name} ");

        if !self.decide(client, "Claude job", &question, &subject, &command, &real) {
            return;
        }

        self.launch_job(client, name, real, git, command);
    }

    /// Starts the approved job `name` in the directory `real` and tells the client what became of it.
    pub(crate) fn launch_job(
        &self,
        client: Client,
        name: &str,
        real: String,
        git: bool,
        command: HostCommand,
    ) {
        match self.jobs.start(client, name, real, git, command) {
            Ok(id) => {
                self.note("job-start", &format!("job={name} id={id}"));
                self.succeed(client, &format!("started {name}\n"));
            }
            Err(message) => self.fail_job(client, name, &message),
        }
    }

    pub(crate) fn fail_job(&self, client: Client, name: &str, message: &str) {
        self.note(
            "job-failed",
            &format!("job={name} error={}", json_string(message)),
        );
        self.reply(client, message);
    }
}

fn create_private(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}
