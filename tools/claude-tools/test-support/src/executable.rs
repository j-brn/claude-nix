//! The scripts that stand in for programs, and the `bash` that runs them.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

/// The `bash` that runs the fake scripts, taken from `PATH`.
pub fn bash() -> PathBuf {
    env::split_paths(&env::var_os("PATH").unwrap())
        .map(|dir| dir.join("bash"))
        .find(|path| path.is_file())
        .expect("bash on PATH")
}

/// Writes `content` to `path` as an executable, creating the file in a separate process.
pub fn install_executable(path: &Path, content: &str) {
    let tmp = path.with_extension("tmp");

    fs::write(&tmp, content).unwrap();
    // A write fd opened in this multithreaded process leaks into concurrent spawns, causing ETXTBSY.
    let status = Command::new("install")
        .args(["-m", "755"])
        .arg(&tmp)
        .arg(path)
        .status();
    assert!(status.unwrap().success());
    fs::remove_file(&tmp).unwrap();
}
