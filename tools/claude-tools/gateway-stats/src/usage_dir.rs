//! The files of the statistics: what the gateway records, and what is made of it.

use std::collections::BTreeSet;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use usage_format::{DayName, Machine, Sha256Hex};

use crate::files::{self, if_exists};

/// The time of the last change that a downloaded day gets, which no rollup has.
pub const DOWNLOADED: SystemTime = SystemTime::UNIX_EPOCH;

/// The directory that the gateway writes, `usage`, and the one that it cannot, `state`.
pub struct UsageDir {
    usage: PathBuf,
    state: PathBuf,
}

/// The files `<day><suffix>` of one directory.
pub struct DayDir {
    path: PathBuf,
    suffix: &'static str,
}

impl UsageDir {
    /// The files in these directories, which need not exist.
    pub fn new(usage: &Path, state: &Path) -> Self {
        Self {
            usage: usage.to_path_buf(),
            state: state.to_path_buf(),
        }
    }

    /// Creates the directory for the totals and takes its lock, which lasts as long as the
    /// returned file is open. `None` when another process has it.
    pub fn lock(&self) -> io::Result<Option<File>> {
        files::create_dir(&self.state)?;

        let file = File::options()
            .create(true)
            .append(true)
            .open(self.state.join("stats.lock"))?;

        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    /// The gateway's records, one line per call.
    pub fn raw(&self) -> DayDir {
        DayDir {
            path: self.usage.join("raw"),
            suffix: ".jsonl",
        }
    }

    /// The totals of this machine.
    pub fn local(&self) -> DayDir {
        DayDir {
            path: self.state.join("rollup/local"),
            suffix: ".json",
        }
    }

    /// The totals of this machine's tasks, whose ids stand in place of the projects.
    pub fn tasks(&self) -> DayDir {
        DayDir {
            path: self.state.join("rollup/tasks"),
            suffix: ".json",
        }
    }

    /// The totals of another machine.
    pub fn peer(&self, machine: &Machine) -> DayDir {
        DayDir {
            path: self.state.join("rollup/peers").join(machine.as_str()),
            suffix: ".json",
        }
    }

    /// The other machines that have a directory here.
    pub fn peers(&self) -> io::Result<BTreeSet<Machine>> {
        let dir = self.state.join("rollup/peers");

        Ok(names(&dir)?
            .into_iter()
            .filter(|name| dir.join(name).is_dir())
            .filter_map(|name| Machine::new(name).ok())
            .collect())
    }

    /// The list of the gateway's accounts.
    pub fn accounts(&self) -> PathBuf {
        self.usage.join("accounts.json")
    }

    /// The limits of the gateway's accounts.
    pub fn limits(&self) -> PathBuf {
        self.usage.join("limits.json")
    }

    /// The names of this machine's tasks.
    pub fn task_names(&self) -> PathBuf {
        self.state.join("task-names.json")
    }

    /// The outcome of the last sync.
    pub fn sync(&self) -> PathBuf {
        self.state.join("sync.json")
    }
}

impl DayDir {
    /// The file of `day`, which need not exist.
    pub fn path(&self, day: DayName) -> PathBuf {
        self.path.join(format!("{day}{}", self.suffix))
    }

    /// Creates the directory.
    pub fn create(&self) -> io::Result<()> {
        files::create_dir(&self.path)
    }

    /// Removes the directory with all its files.
    pub fn remove(&self) -> io::Result<()> {
        fs::remove_dir_all(&self.path)
    }

    /// The days that have a file.
    pub fn days(&self) -> io::Result<BTreeSet<DayName>> {
        Ok(names(&self.path)?
            .iter()
            .filter_map(|name| name.strip_suffix(self.suffix)?.parse().ok())
            .collect())
    }

    /// When the file of `day` last changed, `None` without one.
    pub fn modified(&self, day: DayName) -> io::Result<Option<SystemTime>> {
        if_exists(fs::metadata(self.path(day)).and_then(|file| file.modified()))
    }

    /// The hash of the file of `day`, `None` without one.
    pub fn hash(&self, day: DayName) -> io::Result<Option<Sha256Hex>> {
        let bytes = if_exists(fs::read(self.path(day)))?;

        Ok(bytes.map(|bytes| Sha256Hex::of(&bytes)))
    }
}

fn names(dir: &Path) -> io::Result<Vec<String>> {
    let Some(entries) = if_exists(fs::read_dir(dir))? else {
        return Ok(Vec::new());
    };
    let names: io::Result<Vec<_>> = entries
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect();

    Ok(names?
        .into_iter()
        .filter_map(|name| name.into_string().ok())
        .collect())
}
