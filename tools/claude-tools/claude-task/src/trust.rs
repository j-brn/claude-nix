//! Folder trust in `~/.claude.json`: which directories lack it, and recording it.

use std::fs::{File, Metadata, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::Duration;
use std::{fs, thread};

use host_service::json_string;
use nix::fcntl::OFlag;
use nix::unistd::getuid;
use serde_json::{Value, json};

const MAX_CLAUDE_JSON: u64 = 16 * 1024 * 1024;

pub(crate) fn folder_trust(path: &Path, paths: Vec<String>) -> Vec<String> {
    let Some((_, _, state)) = read_claude_json(path) else {
        eprintln!(
            "Notice: folder trust could not be checked or recorded, since {} is missing, not a \
             writable regular file of this user with a single link or not a JSON object.",
            path.display()
        );
        return Vec::new();
    };

    paths
        .into_iter()
        .filter(|dir| state["projects"][dir.as_str()]["hasTrustDialogAccepted"] != true)
        .collect()
}

// Jails hold the file's inode through a bind mount, so it is rewritten in place, never replaced.
pub(crate) fn record_trust(path: &Path, paths: &[String]) -> Result<(), String> {
    let failed = |e: &str| format!("{}: {e}", path.display());

    let mut reason = "";

    for attempt in 0..3 {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(50));
        }

        let Some((file, read, mut state)) = read_claude_json(path) else {
            reason = "unusable";
            continue;
        };
        let projects = state
            .as_object_mut()
            .and_then(|state| {
                state
                    .entry("projects")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
            })
            .ok_or_else(|| failed("projects is not an object"))?;
        let mut changed = false;

        for dir in paths {
            let project = projects
                .entry(dir.as_str())
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .ok_or_else(|| failed(&format!("project {} is not an object", json_string(dir))))?;

            changed |= project.insert("hasTrustDialogAccepted".into(), Value::Bool(true))
                != Some(Value::Bool(true));
        }

        if !changed {
            return Ok(());
        }

        let mut bytes = vec![0; MAX_CLAUDE_JSON as usize];
        let mut rest = bytes.as_mut_slice();

        // A write past the slice's end fails, so a deeply nested file cannot expand without bound.
        serde_json::to_writer_pretty(&mut rest, &state).map_err(|_| {
            failed(&format!(
                "pretty-printed it would exceed {MAX_CLAUDE_JSON} bytes"
            ))
        })?;

        let len = MAX_CLAUDE_JSON as usize - rest.len();

        bytes.truncate(len);

        // Unlike mtime, a jail cannot set ctime back.
        let unchanged = file.metadata().is_ok_and(|now| {
            (now.ctime(), now.ctime_nsec(), now.len())
                == (read.ctime(), read.ctime_nsec(), read.len())
        }) && fs::symlink_metadata(path)
            .is_ok_and(|named| (named.dev(), named.ino()) == (read.dev(), read.ino()));

        if unchanged {
            return file
                .write_all_at(&bytes, 0)
                .and_then(|()| file.set_len(len as u64))
                .map_err(|e| format!("{} may be damaged by a failed write: {e}", path.display()));
        }
        reason = "changing";
    }

    Err(failed(&format!("still {reason} after 3 attempts")))
}

fn read_claude_json(path: &Path) -> Option<(File, Metadata, Value)> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK).bits())
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;

    if !meta.is_file()
        || meta.uid() != getuid().as_raw()
        || meta.nlink() != 1
        || meta.len() > MAX_CLAUDE_JSON
    {
        return None;
    }

    let mut text = Vec::new();

    (&file)
        .take(MAX_CLAUDE_JSON + 1)
        .read_to_end(&mut text)
        .ok()?;

    if text.len() as u64 > MAX_CLAUDE_JSON {
        return None;
    }

    let state: Value = serde_json::from_slice(&text).ok()?;

    state.is_object().then_some((file, meta, state))
}
