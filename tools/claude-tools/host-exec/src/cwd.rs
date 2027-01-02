//! The check of the directory that a request names.

use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Component, Path};

use nix::fcntl::{AT_FDCWD, OFlag, OpenHow, ResolveFlag, openat2};

use crate::broker::{Broker, Client};
use crate::request::{Refusal, validate};

impl Broker {
    /// The directory `cwd` that `cmd` is to run in, or `None` when the command is refused. `cwd` has to
    /// be the real path: one reached through a symlink is refused like one outside, since the jail can
    /// lead it past any host path. The clients name their directory by the real path.
    pub(crate) fn check(&self, client: Client, cmd: &str, cwd: &str, reason: &str) -> Option<File> {
        validate(cmd, cwd, reason)
            .and_then(|()| self.open_shared(cwd))
            .map_err(|refusal| self.invalid(client, refusal, cmd))
            .ok()
    }

    fn open_shared(&self, cwd: &str) -> Result<File, Refusal> {
        let path = Path::new(cwd);

        // Before the kernel walks the path, since the time of that tells whether a host path exists.
        if !path.starts_with(&self.root)
            || path.components().any(|part| part == Component::ParentDir)
        {
            return Err(Refusal::CwdOutside);
        }

        open_dir(cwd).map_err(|_| Refusal::CwdMissing)
    }
}

/// Opens the directory whose real path is `path`. Following a symlink and comparing the real path
/// afterwards would not do, since the jail can rename the directory to `path` in between.
pub(crate) fn open_dir(path: &str) -> io::Result<File> {
    let how = OpenHow::new()
        .flags(OFlag::O_PATH | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC)
        .resolve(ResolveFlag::RESOLVE_NO_SYMLINKS);
    let dir = File::from(openat2(AT_FDCWD, path, how)?);
    let real = fs::read_link(format!("/proc/self/fd/{}", dir.as_raw_fd()))?;

    // As text, since paths also compare equal when one ends in `/` or `/.`.
    if real.as_os_str() != path {
        return Err(io::ErrorKind::NotFound.into());
    }

    Ok(dir)
}

#[cfg(test)]
mod tests {
    use nix::errno::Errno;

    use super::*;

    #[test]
    fn a_directory_is_opened_by_its_real_path_only() {
        assert!(open_dir("/proc").is_ok());

        for path in ["/proc/", "/proc/.", "//proc", "/proc/../proc"] {
            assert!(open_dir(path).is_err(), "{path}");
        }

        for path in ["/proc/self", "/proc/self/fd"] {
            let error = open_dir(path).unwrap_err();

            assert_eq!(error.raw_os_error(), Some(Errno::ELOOP as i32), "{path}");
        }
    }
}
