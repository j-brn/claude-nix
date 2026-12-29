use std::fs;
use std::path::Path;
use std::process::Command;

use test_support::{tmpfs_dir, unique};

use crate::fixture::{command, serve};

fn failure(command: &mut Command) -> String {
    let output = command.output().unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();

    assert!(!output.status.success(), "{stderr}");

    stderr
}

#[test]
fn a_service_with_bad_settings_does_not_start() {
    let dir = tmpfs_dir(Path::new(&unique("review-start")));
    let empty = dir.join("empty");
    let token = dir.join("token");

    fs::write(&empty, " \n").unwrap();
    fs::write(&token, "the-token\n").unwrap();

    for (file, ports, reason) in [
        (&empty, "1-2", "the token file is empty"),
        (&token, "2-1", "--ports"),
        (&token, "2", "--ports"),
    ] {
        let stderr = failure(
            command("connect")
                .args(["--listen", "127.0.0.1:0", "--relay", "https://localhost"])
                .args(["--ports", ports])
                .arg("--token-file")
                .arg(file)
                .arg("--state-file")
                .arg(dir.join("state.json")),
        );

        assert!(stderr.contains(reason), "{stderr}");
        assert!(!stderr.contains("the-token"), "{stderr}");
    }

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_relay_with_bad_settings_does_not_start() {
    let stderr = failure(serve().args(["--token-hash", "three=the-token"]));

    assert!(stderr.contains("token hash 3: "), "{stderr}");
    assert!(!stderr.contains("the-token"), "{stderr}");
}
