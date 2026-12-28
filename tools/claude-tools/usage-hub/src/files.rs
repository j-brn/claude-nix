//! Files that are only ever replaced whole.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use usage_format::{Int53, Invalid};

const SUFFIX: &str = ".json";
const UNFINISHED: &str = ".new";

/// Why received content was not stored.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Invalid(#[from] Invalid),
    #[error("writing the file")]
    Io(#[from] io::Error),
}

/// Content that is on the disk but not yet in its place, and is removed unless it gets there.
pub struct Replacement {
    unfinished: PathBuf,
    target: PathBuf,
}

impl Replacement {
    /// Writes `bytes` beside the file `<name>.json` of `dir`.
    pub fn write(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<Self> {
        static COUNT: AtomicU64 = AtomicU64::new(0);

        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let replacement = Self {
            unfinished: dir.join(format!("{name}.{count}{UNFINISHED}")),
            target: dir.join(format!("{name}{SUFFIX}")),
        };
        let mut file = File::create_new(&replacement.unfinished)?;

        file.write_all(bytes)?;
        file.sync_all()?;

        Ok(replacement)
    }

    /// Puts the content in the place of the file.
    pub fn publish(self) -> io::Result<()> {
        fs::rename(&self.unfinished, &self.target)
    }
}

impl Drop for Replacement {
    fn drop(&mut self) {
        // Once published there is nothing left to remove.
        let _ = fs::remove_file(&self.unfinished);
    }
}

/// Reads the file `<name>.json` of `dir`.
pub fn read(dir: &Path, name: &str) -> io::Result<Vec<u8>> {
    fs::read(dir.join(format!("{name}{SUFFIX}")))
}

/// Creates `dir` or reads its files, and removes unfinished ones. `parse` gets the name without
/// `.json`, the bytes and the time of the last change; a file it refuses is named on stderr and
/// left out.
pub fn load<T>(
    dir: &Path,
    parse: impl Fn(&str, &[u8], Int53) -> Result<T, Invalid>,
) -> io::Result<Vec<T>> {
    let mut loaded = Vec::new();

    fs::create_dir_all(dir)?;

    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();

        if name.ends_with(UNFINISHED) {
            fs::remove_file(&path)?;
            continue;
        }

        let content = || -> Result<T> {
            let name = name.strip_suffix(SUFFIX).context("the name has no .json")?;
            let changed = fs::metadata(&path)?.modified()?;

            Ok(parse(name, &fs::read(&path)?, changed.into())?)
        };

        match content() {
            Ok(content) => loaded.push(content),
            Err(e) => eprintln!("claude-usage-hub: skipped {path:?}: {e:#}"),
        }
    }

    Ok(loaded)
}
