//! The directories of the fixtures.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{fs, process};

/// A name starting with `prefix` that no other running test has, for a fixture's directory.
pub fn unique(prefix: &str) -> String {
    static COUNT: AtomicUsize = AtomicUsize::new(0);

    format!(
        "{prefix}-{}-{}",
        process::id(),
        COUNT.fetch_add(1, Ordering::SeqCst)
    )
}

/// Creates an empty directory under `/tmp` named like `base`, because sockets in a long nix build dir overflow sun_path.
pub fn short_socket_dir(base: &Path) -> PathBuf {
    fresh_dir(Path::new("/tmp"), base)
}

/// Creates an empty directory in `/dev/shm` named like `base`: as short as [`short_socket_dir`],
/// and its files never wait for a busy disk. It may be mounted `noexec`.
pub fn tmpfs_dir(base: &Path) -> PathBuf {
    fresh_dir(Path::new("/dev/shm"), base)
}

fn fresh_dir(parent: &Path, base: &Path) -> PathBuf {
    let dir = parent.join(base.file_name().unwrap());

    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).unwrap();

    dir
}
