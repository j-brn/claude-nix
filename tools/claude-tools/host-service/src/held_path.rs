//! Opening and judging paths that a jail may swap at any moment.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use nix::fcntl::OFlag;
use nix::unistd::geteuid;

/// Whether `dir` is a git repository of this user, judged without running git; `git` is the lstat
/// of its `.git`.
pub fn is_repository(dir: &Path, git: &Metadata) -> bool {
    let euid = geteuid().as_raw();
    let path = dir.join(".git");
    let mut prefix = [0; 8];

    fs::metadata(dir).is_ok_and(|meta| meta.uid() == euid)
        && git.uid() == euid
        && if git.is_dir() {
            path.join("HEAD").symlink_metadata().is_ok()
        } else {
            git.is_file()
                && open_regular(&path).is_ok_and(|mut file| file.read_exact(&mut prefix).is_ok())
                && &prefix == b"gitdir: "
        }
}

/// Opens the regular file `path` without following a symlink or blocking: a jail that can write
/// the parent may swap the file for a FIFO or a symlink after any lstat.
///
/// # Errors
///
/// Fails when `path` cannot be opened or is not a regular file.
pub fn open_regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK).bits())
        .open(path)?;

    if !file.metadata()?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }

    Ok(file)
}

/// Opens `path` with `O_PATH | O_NOFOLLOW` and returns the file with its real path, which
/// differs from `path` when a component before the last is a symlink.
///
/// # Errors
///
/// Fails when `path` cannot be opened or its real path cannot be read.
pub fn open_held(path: &Path) -> io::Result<(File, PathBuf)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((OFlag::O_PATH | OFlag::O_NOFOLLOW).bits())
        .open(path)?;
    let real = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;

    Ok((file, real))
}
