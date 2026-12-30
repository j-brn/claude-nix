//! The check of the directory that a request names.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use host_service::{json_string, printable};
use nix::fcntl::OFlag;

use crate::broker::{Broker, Client};
use crate::request::{Refusal, validate};

const MAX_CWD: usize = 300;

impl Broker {
    /// The directory `cwd` that `cmd` is to run in and its real path, or `None` when the command is
    /// refused.
    pub(crate) fn check(
        &self,
        client: Client,
        cmd: &str,
        cwd: &str,
        reason: &str,
    ) -> Option<(File, String)> {
        if let Err(refusal) = validate(cmd, cwd, reason) {
            self.invalid(client, refusal, cmd);
            return None;
        }

        let Ok(dir) = open_dir(cwd) else {
            self.invalid(client, Refusal::CwdMissing, cmd);
            return None;
        };
        let real = self.check_cwd(client, cmd, &dir)?;

        Some((dir, real))
    }

    fn check_cwd(&self, client: Client, cmd: &str, dir: &File) -> Option<String> {
        let real = match opened_path(dir) {
            Ok(real) => real,
            Err(e) => {
                self.note(
                    "error",
                    &format!("cwd unreadable: {e} cmd={}", json_string(cmd)),
                );
                self.reply(client, &format!("could not start: {e}"));
                return None;
            }
        };

        if !real.starts_with(&self.root) {
            self.invalid(client, Refusal::CwdOutside, cmd);
            return None;
        }

        // The jail can name a directory with control characters and reach it through an ASCII symlink.
        let Some(real) = real.to_str().filter(|real| printable(real.as_bytes())) else {
            self.invalid(client, Refusal::ControlChar, cmd);
            return None;
        };

        if real.len() > MAX_CWD {
            self.invalid(client, Refusal::CwdLength, cmd);
            return None;
        }

        Some(real.to_owned())
    }
}

pub(crate) fn open_dir(path: &str) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags((OFlag::O_PATH | OFlag::O_DIRECTORY).bits())
        .open(path)
}

/// Where the open `dir` is now.
pub(crate) fn opened_path(dir: &File) -> io::Result<PathBuf> {
    fs::read_link(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}
