//! The scan on stdin: the paths in use, or nothing when the scan is incomplete.

use std::ffi::OsStr;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

const SCAN_DONE: &[u8] = b"agent-sweep: scan complete";
const DELETED: &[u8] = b" (deleted)";
const JOB: &[u8] = b"job:";

pub(crate) struct Busy {
    /// What processes have open or work in.
    pub(crate) paths: Vec<PathBuf>,
    /// The repositories of running jobs and sessions.
    pub(crate) jobs: Vec<PathBuf>,
}

pub(crate) fn read_scan() -> Option<Busy> {
    let mut scan = Vec::new();

    io::stdin().read_to_end(&mut scan).ok()?;

    let mut items: Vec<&[u8]> = scan
        .strip_suffix(b"\0")
        .unwrap_or(&scan)
        .split(|&byte| byte == 0)
        .collect();

    if items.pop() != Some(SCAN_DONE) {
        return None;
    }

    let mut busy = Busy {
        paths: Vec::new(),
        jobs: Vec::new(),
    };

    for item in items {
        match item.strip_prefix(JOB) {
            Some(root) => busy.jobs.push(path(root)),
            None => busy
                .paths
                .push(path(item.strip_suffix(DELETED).unwrap_or(item))),
        }
    }

    (!busy.paths.is_empty()).then_some(busy)
}

fn path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsStr::from_bytes(bytes))
}
