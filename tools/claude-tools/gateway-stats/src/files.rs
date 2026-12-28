//! Files that are only ever replaced whole.

use std::fs::{self, DirBuilder, File};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::time::SystemTime;

/// Creates `dir` and its parents, for this user alone.
pub fn create_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

/// Replaces the file at `path`. Its time of the last change becomes `modified`, if given.
pub fn replace(path: &Path, bytes: &[u8], modified: Option<SystemTime>) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        create_dir(dir)?;
    }

    // One tick runs at a time, so nothing else writes to this name.
    let unfinished = path.with_extension("new");
    let mut file = File::create(&unfinished)?;

    file.write_all(bytes)?;

    if let Some(modified) = modified {
        file.set_modified(modified)?;
    }

    file.sync_all()?;
    fs::rename(&unfinished, path)
}

/// The result of an access to a file or directory, `None` when that does not exist.
pub fn if_exists<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
