use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

use crate::fixture::{Fixture, IDLE_SCAN, SCAN_DONE, cargo_profile_dir, cargo_unit, real};

#[test]
fn target_content_without_cargo_marker_is_kept() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-tracked-target");

    f.worktree(&wt);
    fs::create_dir_all(wt.join("target/debug")).unwrap();
    fs::write(wt.join("target/debug/file.txt"), "tracked\n").unwrap();
    f.git(&wt, &["add", "target/debug/file.txt"]);
    f.git(&wt, &["commit", "-q", "-m", "track target dir"]);
    f.backdate(&wt);
    f.sweep_idle();
    assert!(
        wt.join("target/debug/file.txt").exists(),
        "target dir without a file that marks cargo output was touched"
    );
}

#[test]
fn cargo_output_and_node_modules_go_and_verify_reports_stay() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-cargo");
    let label = wt.join("target/verify/label");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    cargo_profile_dir(&wt.join("target/x86_64-unknown-linux-gnu/release"));
    fs::create_dir_all(&label).unwrap();
    fs::write(label.join("board.md"), "report\n").unwrap();
    symlink("board.md", label.join("board-link.md")).unwrap();
    fs::create_dir_all(wt.join("node_modules/pkg")).unwrap();
    fs::write(wt.join("node_modules/pkg/index.js"), "x\n").unwrap();
    f.backdate(&wt);
    f.sweep_idle();
    assert!(
        !wt.join("target/debug").exists(),
        "debug profile dir was not deleted"
    );
    assert!(
        !wt.join("target/x86_64-unknown-linux-gnu/release").exists(),
        "release profile dir was not deleted"
    );
    assert!(
        !wt.join("node_modules").exists(),
        "node_modules was not deleted"
    );
    assert!(
        label.join("board.md").exists(),
        "verify evidence was deleted"
    );
    assert!(
        label.join("board-link.md").is_symlink(),
        "verify symlink was deleted"
    );
    assert!(
        wt.is_dir(),
        "worktree with remaining verify content was removed"
    );
}

#[test]
fn newer_cargo_output_goes_and_unmarked_target_content_stays() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-newer-cargo");
    let target = wt.join("target");
    let split = target.join("build-dir/debug");
    let reports = target.join("reports/build/label/1");

    f.worktree(&wt);
    cargo_unit(&target.join("debug"), "dep", 1, &[]);
    cargo_unit(
        &target.join("x86_64-unknown-linux-gnu/release"),
        "dep",
        2,
        &[],
    );
    fs::create_dir_all(split.join("build")).unwrap();
    fs::write(split.join(".cargo-build-lock"), "").unwrap();
    fs::create_dir_all(reports.join("fingerprint")).unwrap();
    fs::write(reports.join("fingerprint/report.json"), "{}\n").unwrap();
    f.backdate(&wt);
    f.sweep_idle();

    for profile in [
        "debug",
        "x86_64-unknown-linux-gnu/release",
        "build-dir/debug",
    ] {
        assert!(!target.join(profile).exists(), "{profile} was not deleted");
    }

    assert!(
        reports.join("fingerprint/report.json").exists(),
        "target content that cargo did not write was deleted"
    );
}

#[test]
fn unreadable_directory_fails_closed() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-unreadable");
    let locked = wt.join("target/locked");

    f.worktree(&wt);
    fs::create_dir_all(locked.join("deep")).unwrap();
    fs::write(locked.join("deep/file"), "x\n").unwrap();
    cargo_profile_dir(&wt.join("target/debug"));
    f.worktree(&locked.join("deep/inner"));
    f.backdate(&wt);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

    let run = f.sweep(&[f.root.to_str().unwrap()], &IDLE_SCAN);

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(run.status.success(), "sweep failed: {}", run.stderr);
    assert!(
        locked.join("deep/file").exists(),
        "unreadable dir was deleted despite a find error"
    );
    assert!(
        wt.join("target/debug").exists(),
        "a walk error did not keep the worktree from counting as idle"
    );
}

#[test]
fn main_checkout_gets_cargo_sweep() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let log = f.base.join("cargo.log");
    let repo = f.repo.display();
    let run = f.sweep(&["--dry-run", f.root.to_str().unwrap()], &IDLE_SCAN);

    assert!(
        run.stdout
            .contains(&format!("would run cargo sweep --time 7 in {repo} (")),
        "{}",
        run.stdout
    );
    assert!(!log.exists(), "dry-run ran cargo");
    assert!(
        f.sweep_idle()
            .contains(&format!("run cargo sweep --time 7 in {repo} ("))
    );
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        format!("sweep --time 7 {repo}|true||\n")
    );
    assert!(
        f.repo.join("target/swept").exists(),
        "cargo-sweep could not write target"
    );
    assert!(
        !f.repo.join("escaped").exists(),
        "cargo-sweep wrote outside target"
    );
    f.sweep_with(&[&real(&f.repo), SCAN_DONE]);
    assert_eq!(
        fs::read_to_string(&log).unwrap().lines().count(),
        1,
        "busy main checkout got cargo sweep"
    );
}
