use std::fs;

use crate::fixture::{
    Fixture, IDLE_SCAN, SCAN_DONE, SETTINGS, WORKER, cargo_profile_dir, no_userns_mounts,
};

const INCOMPLETE: &str = "agent-sweep: incomplete process scan on stdin, doing nothing\n";

#[test]
fn dry_run_changes_nothing() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("dry-wt");
    let gone = f.root.join("dry-wt-gone");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.backdate(&wt);
    f.worktree(&gone);
    fs::remove_dir_all(&gone).unwrap();

    let before = f.git(&f.repo, &["worktree", "list", "--porcelain"]);
    let run = f.sweep(&["--dry-run", f.root.to_str().unwrap()], &IDLE_SCAN);

    assert!(run.status.success(), "sweep failed: {}", run.stderr);
    assert_eq!(
        f.git(&f.repo, &["worktree", "list", "--porcelain"]),
        before,
        "dry-run changed git worktree list --porcelain output"
    );
    assert!(wt.exists(), "dry-run removed a worktree");
    assert!(
        wt.join("target/debug").exists(),
        "dry-run deleted cargo output"
    );
    assert!(
        run.stdout
            .contains(&format!("would remove worktree {} (", wt.display())),
        "dry-run did not report the strip-eligible worktree as removable: {}",
        run.stdout
    );
}

#[test]
fn incomplete_scan_does_nothing() {
    let f = Fixture::without_namespaces();
    let wt = f.root.join("dry-wt");
    let root = f.root.to_str().unwrap();

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.backdate(&wt);

    for scan in [&[][..], &["/nonexistent"], &[SCAN_DONE]] {
        let run = f.sweep(&[root], scan);

        assert_eq!(run.status.code(), Some(1), "worker ran on scan {scan:?}");
        assert_eq!(run.stderr, INCOMPLETE);
    }

    assert!(
        wt.join("target/debug").exists(),
        "worker acted without a complete scan"
    );

    // Only proving the worktree eligible needs the namespaced probes.
    if no_userns_mounts() {
        return;
    }

    f.sweep_idle();
    assert!(
        !wt.exists(),
        "worktree was not eligible, so the check above proved nothing"
    );
}

#[test]
fn missing_or_relative_root_is_refused() {
    let f = Fixture::without_namespaces();
    let wt = f.root.join("dry-wt");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.backdate(&wt);

    for args in [&[][..], &["Code"], &["--dry-run"]] {
        let run = f.sweep(args, &IDLE_SCAN);

        assert_eq!(run.status.code(), Some(2), "worker accepted {args:?}");
        assert!(run.stderr.contains("ROOT"), "{args:?}: {}", run.stderr);
    }

    assert!(
        wt.join("target/debug").exists(),
        "worker acted without an absolute ROOT"
    );
}

#[test]
fn idle_hours_setting_keeps_a_younger_worktree() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-idle-hours");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.backdate(&wt);
    f.sweep_idle_with("AGENT_SWEEP_IDLE_HOURS", "72");
    assert!(
        wt.join("target/debug").exists(),
        "worktree idle for less than AGENT_SWEEP_IDLE_HOURS was stripped"
    );
    f.sweep_idle_with("AGENT_SWEEP_IDLE_HOURS", "47");
    assert!(
        !wt.exists(),
        "worktree idle for more than AGENT_SWEEP_IDLE_HOURS was kept"
    );
}

#[test]
fn cargo_sweep_days_setting_reaches_cargo_sweep() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let repo = f.repo.display();

    fs::write(f.repo.join("Cargo.toml"), "").unwrap();
    fs::create_dir_all(f.repo.join("target")).unwrap();
    assert!(
        f.sweep_idle_with("AGENT_SWEEP_CARGO_DAYS", "30")
            .contains(&format!("run cargo sweep --time 30 in {repo} ("))
    );
    assert_eq!(
        fs::read_to_string(f.base.join("cargo.log")).unwrap(),
        format!("sweep --time 30 {repo}|true||\n")
    );
}

#[test]
fn branches_setting_replaces_the_default_branches() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-trunk");

    f.git(&f.repo, &["branch", "-m", "main", "trunk"]);
    f.worktree(&wt);
    f.backdate(&wt);
    f.sweep_idle();
    assert!(
        wt.is_dir(),
        "worktree removed without any default branch present"
    );
    f.sweep_idle_with(
        "AGENT_SWEEP_BRANCHES",
        "refs/heads/release:refs/heads/trunk",
    );
    assert!(
        !wt.exists(),
        "worktree merged into a configured branch was kept"
    );
}

#[test]
fn invalid_settings_are_refused() {
    let f = Fixture::without_namespaces();
    let wt = f.root.join("wt-invalid");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.backdate(&wt);

    for (name, value) in [
        ("AGENT_SWEEP_IDLE_HOURS", "a day"),
        ("AGENT_SWEEP_IDLE_HOURS", "0"),
        ("AGENT_SWEEP_CARGO_DAYS", "-1"),
        ("AGENT_SWEEP_CARGO_DAYS", "0"),
        ("AGENT_SWEEP_BRANCHES", "refs/heads/main:--all"),
    ] {
        let run = f.sweep_env(&[(name, value)], &[f.root.to_str().unwrap()], &IDLE_SCAN);

        assert_eq!(run.status.code(), Some(2), "{name}={value}");
        assert!(run.stderr.contains(name), "{name}={value}: {}", run.stderr);
    }

    assert!(
        wt.join("target/debug").exists(),
        "worker acted on an invalid setting"
    );
}

#[test]
fn missing_settings_are_refused() {
    let f = Fixture::without_namespaces();
    let wt = f.root.join("wt-missing");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.backdate(&wt);

    for (name, _) in SETTINGS {
        let run = f.run(
            f.command(WORKER)
                .envs(SETTINGS)
                .env_remove(name)
                .arg(&f.root),
            b"/nonexistent\0agent-sweep: scan complete\0",
        );

        assert_eq!(run.status.code(), Some(2), "{name} unset");
        assert!(run.stderr.contains(name), "{name} unset: {}", run.stderr);
    }

    assert!(
        wt.join("target/debug").exists(),
        "worker acted without its settings"
    );
}
