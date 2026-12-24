use std::process::Command;

use crate::fixture::{Fixture, MCP_FILTER};

#[test]
fn main_exit_codes() {
    let f = Fixture::start();
    let base = &f.base;
    let missing = format!("{base}/missing");
    let rootlink = format!("{base}/rootlink");
    let cases = [
        (missing.as_str(), "No such file or directory"),
        (
            rootlink.as_str(),
            "must be an absolute path without symlinks",
        ),
        ("code", "must be an absolute path without symlinks"),
    ];

    for (root, message) in cases {
        let output = Command::new(MCP_FILTER)
            .args(["0", "1", root])
            .current_dir(base)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);

        assert_eq!(output.status.code(), Some(1), "{root} {stderr}");
        assert!(stderr.contains(message), "{root} {stderr}");
    }

    let usage = Command::new(MCP_FILTER).arg("x").output().unwrap();

    assert_eq!(usage.status.code(), Some(2));
}
