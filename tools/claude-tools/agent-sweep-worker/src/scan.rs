//! The process scan on stdin: the paths in use, or nothing when the scan is incomplete.

use std::ffi::OsStr;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

const SCAN_DONE: &[u8] = b"agent-sweep: scan complete";
const DELETED: &[u8] = b" (deleted)";

pub(crate) fn read_scan() -> Option<Vec<PathBuf>> {
    let mut scan = Vec::new();

    io::stdin().read_to_end(&mut scan).ok()?;

    let items: Vec<&[u8]> = scan
        .strip_suffix(b"\0")
        .unwrap_or(&scan)
        .split(|&byte| byte == 0)
        .collect();

    match items.split_last() {
        Some((&last, targets)) if last == SCAN_DONE && !targets.is_empty() => Some(
            targets
                .iter()
                .map(|target| {
                    let target = target.strip_suffix(DELETED).unwrap_or(target);

                    PathBuf::from(OsStr::from_bytes(target))
                })
                .collect(),
        ),
        _ => None,
    }
}
