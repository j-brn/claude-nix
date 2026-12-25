//! The stored jobs of a broker: their records, states and logs, and the removal of old ones.

use std::fs::{self, DirBuilder, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use host_service::job::{self, Record, Status};
use host_service::{open_regular, private_dir, wait, without_ld};
use nix::fcntl::{Flock, FlockArg};

use super::{Jobs, STARTING};

const SYSTEMCTL_TIMEOUT: Duration = Duration::from_secs(10);
const LOCK_TIMEOUT: Duration = Duration::from_secs(30);
const LOCK_PAUSE: Duration = Duration::from_millis(200);
const KEPT: Duration = Duration::from_secs(14 * 24 * 60 * 60);
const MAX_LINES: usize = 200;
const MAX_TEXT: usize = 16 * 1024;
// More than the text, since a progress bar rewrites one line many times.
const MAX_READ: u64 = 1024 * 1024;

impl Jobs {
    /// The exclusive lock on the job directory, which all brokers of the user take to start and to
    /// remove jobs, so that no two start the same name. Fails when another one holds it.
    pub(super) fn lock(&self) -> io::Result<Flock<File>> {
        let root = self.home.join(job::ROOT);

        if let Some(parent) = root.parent() {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
        }

        if !private_dir(&root) {
            return Err(io::Error::other(format!(
                "~/{} is not a private directory of the user",
                job::ROOT
            )));
        }

        Flock::lock(File::open(&root)?, FlockArg::LockExclusiveNonblock).map_err(|(_, e)| e.into())
    }

    /// The lock once whoever holds it lets go of it, which a launch may do only after minutes.
    pub(super) fn wait_for_lock(&self) -> Result<Flock<File>, String> {
        let deadline = Instant::now() + LOCK_TIMEOUT;

        loop {
            match self.lock() {
                Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Err(unreadable(e)),
                Err(_) if Instant::now() > deadline => return Err(STARTING.into()),
                Err(_) => thread::sleep(LOCK_PAUSE),
                Ok(lock) => return Ok(lock),
            }
        }
    }

    /// The records of this repository's jobs, newest first.
    pub(super) fn records(&self) -> io::Result<Vec<Record>> {
        let mut records = job::records(&self.home)?;

        records.retain(|record| Path::new(&record.root) == self.root);

        Ok(records)
    }

    pub(super) fn states(&self, records: &[Record]) -> io::Result<Vec<Status>> {
        let ids: Vec<&str> = records.iter().map(|record| &*record.id).collect();

        self.statuses(&ids)
    }

    pub(super) fn statuses(&self, ids: &[&str]) -> io::Result<Vec<Status>> {
        job::states(self.systemctl_command(), ids, job::STATES_TIMEOUT)
    }

    /// The newest job of the name, which is the one a session means by it.
    pub(super) fn newest(&self, name: &str) -> Result<Record, String> {
        self.records()
            .map_err(unreadable)?
            .into_iter()
            .find(|record| record.name == name)
            .ok_or_else(|| format!("this repository has no job named {name}"))
    }

    pub(super) fn check_free(&self, name: &str) -> Result<(), String> {
        let mut records = self.records().map_err(unreadable)?;

        records.retain(|record| record.name == name);

        if self
            .states(&records)
            .map_err(unreadable)?
            .iter()
            .any(|status| status.state.runs())
        {
            return Err(format!(
                "a job named {name} still runs in this repository; take another name or stop it"
            ));
        }

        Ok(())
    }

    pub(super) fn logs(&self, name: &str, lines: usize) -> Result<String, String> {
        let record = self.newest(name)?;

        open_regular(&job::dir(&self.home, &record.id).join(job::LOG))
            .and_then(|mut log| tail(&mut log, lines.clamp(1, MAX_LINES)))
            .map_err(|e| format!("the job's log cannot be read: {e}"))
    }

    /// Removes the jobs of every repository that ended more than [`KEPT`] ago. Goes by the
    /// directories, since one without a readable record would otherwise stay for good.
    pub(super) fn prune(&self) {
        let ids: Vec<String> = fs::read_dir(self.home.join(job::ROOT))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            // Nothing changes the directory after the start, so the others cannot have expired.
            .filter(|entry| modified(&entry.path()).is_some_and(expired))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|id| job::is_id(id.as_bytes()))
            .collect();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();

        // A job whose state cannot be read may still run.
        let Ok(statuses) = self.statuses(&ids) else {
            return;
        };
        let old: Vec<&str> = ids
            .into_iter()
            .zip(statuses)
            .filter(|(id, status)| {
                let log = || modified(&job::dir(&self.home, id).join(job::LOG));

                // The job can change the time of its log, so systemd's comes first.
                !status.state.runs() && status.ended.or_else(log).is_none_or(expired)
            })
            .map(|(id, _)| id)
            .collect();

        self.remove(&old);
    }

    /// Removes the ended jobs `ids` with their units, which stay loaded until then.
    pub(super) fn remove(&self, ids: &[&str]) {
        if ids.is_empty() {
            return;
        }

        // Both fail for a unit that is no longer loaded, which is the aim.
        self.systemctl(&["stop"], ids);
        self.systemctl(&["reset-failed"], ids);

        for id in ids {
            remove_dir(&job::dir(&self.home, id));
        }
    }

    pub(super) fn systemctl(&self, args: &[&str], ids: &[&str]) -> bool {
        let mut command = self.systemctl_command();

        command
            .arg("--user")
            .args(args)
            .args(ids.iter().map(|id| job::unit(id)));

        wait(&mut command, Instant::now() + SYSTEMCTL_TIMEOUT, 0)
            .is_some_and(|(status, _)| status.success())
    }

    fn systemctl_command(&self) -> Command {
        let mut command = Command::new(&self.programs.systemctl);

        command
            .env_clear()
            .envs(self.safe_env.iter().cloned())
            .current_dir("/");
        without_ld(&mut command);

        command
    }
}

pub(super) fn unreadable(e: io::Error) -> String {
    format!("the jobs cannot be read: {e}")
}

pub(super) fn remove_dir(dir: &Path) {
    if let Err(e) = fs::remove_dir_all(dir) {
        eprintln!("host-exec: removing {}: {e}", dir.display());
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::symlink_metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
}

/// Whether `time` is more than [`KEPT`] ago.
fn expired(time: SystemTime) -> bool {
    time.elapsed().is_ok_and(|age| age > KEPT)
}

/// The last `lines` lines of `log`, at most [`MAX_TEXT`] bytes, as text for a terminal.
fn tail(log: &mut File, lines: usize) -> io::Result<String> {
    let start = log.metadata()?.len().saturating_sub(MAX_READ);
    let mut end = Vec::new();

    log.seek(SeekFrom::Start(start))?;
    log.take(MAX_READ).read_to_end(&mut end)?;

    if end.is_empty() {
        return Ok(String::new());
    }

    let text = job::clean(job::last_lines(&end, lines));
    let text = text.strip_suffix('\n').unwrap_or(&text);
    // `clean` leaves only ASCII, so every index is a character boundary.
    let first = (text.len() + 1).saturating_sub(MAX_TEXT);

    Ok(format!("{}\n", &text[first..]))
}
