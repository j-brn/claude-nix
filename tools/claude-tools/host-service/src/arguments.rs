//! Value parsers for the command lines of the host services.

use std::path::PathBuf;

/// A clap value parser that accepts only an absolute path.
///
/// # Errors
///
/// Fails when `path` is relative.
pub fn absolute(path: PathBuf) -> Result<PathBuf, &'static str> {
    path.is_absolute()
        .then_some(path)
        .ok_or("not an absolute path")
}
