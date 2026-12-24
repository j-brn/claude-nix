//! The file rule for agent-written files: plain names, regular files, no way out of their
//! directory, and a fixed table of the types the frame host serves.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

/// Whether `b` may appear in a file name segment or the task name.
pub(crate) fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
}

pub(crate) fn content_type(path: &str) -> Option<&'static str> {
    Some(match path.rsplit_once('.')?.1 {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => return None,
    })
}

/// Whether the segments of `path` are `[A-Za-z0-9._-]`, none empty and none with a leading dot.
pub(crate) fn plain(path: &str) -> bool {
    path.split('/')
        .all(|s| !s.is_empty() && !s.starts_with('.') && s.bytes().all(name_byte))
}

/// `path` below `base` when it is plain, none of its segments is a symlink, it names a regular
/// file and its canonical path lies below `base`.
pub(crate) fn regular(base: &Path, path: &str) -> Option<PathBuf> {
    if !plain(path) {
        return None;
    }

    let mut full = base.to_path_buf();

    for segment in path.split('/') {
        full.push(segment);

        if fs::symlink_metadata(&full).ok()?.file_type().is_symlink() {
            return None;
        }
    }

    let canonical = fs::canonicalize(&full).ok()?;

    (canonical.starts_with(fs::canonicalize(base).ok()?) && canonical.is_file())
        .then_some(canonical)
}

/// The content of the file `path` below `base` under the file rule, at most `max` bytes.
pub(crate) fn read(base: &Path, path: &str, max: u64) -> Result<Vec<u8>> {
    let full = regular(base, path)
        .with_context(|| format!("{path} is not a regular file with a plain name"))?;
    let mut content = Vec::new();

    File::open(&full)
        .and_then(|f| f.take(max + 1).read_to_end(&mut content))
        .with_context(|| format!("reading {path}"))?;
    ensure!(
        content.len() as u64 <= max,
        "{path} is larger than {} KiB",
        max >> 10
    );

    Ok(content)
}
