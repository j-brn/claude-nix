use std::fs;
use std::path::Path;

use crate::fixture::{
    Fixture, IDLE_SCAN, SCAN_DONE, cargo_target, cargo_unit, real, set_mode, stuck_dirs,
};

#[test]
fn nested_target_is_swept_with_its_checkout() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let project = f.repo.join("services/api");
    let unit = cargo_unit(&cargo_target(&project).join("debug"), "serde", 1, &[]);

    f.backdate(&f.repo);
    f.sweep_old_output(&[], &[&real(&f.repo), SCAN_DONE]);
    assert!(unit.exists(), "nested target of a busy checkout was swept");

    f.sweep_old_output(&[], &IDLE_SCAN);
    assert!(!unit.exists(), "unused unit of a nested target was kept");
    assert!(project.join("target/swept").exists(), "no cargo-sweep run");
    assert!(
        !project.join("escaped").exists(),
        "cargo-sweep wrote outside the nested target"
    );
}

#[test]
fn nested_targets_without_marker_or_with_tracked_files_are_kept() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let unmarked = cargo_target(&f.repo.join("unmarked"));
    let tracked = cargo_target(&f.repo.join("tracked"));
    let no_project = cargo_target(&f.repo.join("no-project"));
    let units = [&unmarked, &tracked, &no_project]
        .map(|target| cargo_unit(&target.join("debug"), "serde", 1, &[]));

    fs::remove_file(unmarked.join("CACHEDIR.TAG")).unwrap();
    fs::remove_file(f.repo.join("no-project/Cargo.toml")).unwrap();
    f.git(&f.repo, &["add", "tracked/target/CACHEDIR.TAG"]);
    f.backdate(&f.repo);

    let log = f.sweep_old_output(&[], &IDLE_SCAN).stdout;

    assert_eq!(log, "", "something was swept");

    for unit in units {
        assert!(unit.exists(), "{} was removed", unit.display());
    }
}

#[test]
fn targets_in_other_repositories_and_skipped_directories_are_kept() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let unit_in = |project: &Path| cargo_unit(&cargo_target(project).join("debug"), "dep", 1, &[]);
    let other = f.repo.join("other");
    let worktree = f.repo.join("worktree");
    let mut units = vec![unit_in(&f.repo.join("node_modules/pkg"))];

    units.push(unit_in(&f.repo.join(".claude/scratch")));
    units.push(unit_in(&f.repo.join("target/package/crate")));
    f.git(&f.repo, &["init", "-q", other.to_str().unwrap()]);
    units.push(unit_in(&other));
    f.worktree(&worktree);
    units.push(unit_in(&worktree.join("nested")));
    f.git(&f.repo, &["worktree", "lock", worktree.to_str().unwrap()]);
    f.backdate(&f.repo);

    // The other repository is busy, so only the outer checkout could sweep it.
    f.sweep_old_output(&[], &[&real(&other), SCAN_DONE]);

    for unit in units {
        assert!(unit.exists(), "{} was removed", unit.display());
    }
}

#[test]
fn nested_target_of_an_idle_worktree_is_stripped() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-nested");

    f.worktree(&wt);

    let target = cargo_target(&wt.join("service"));

    cargo_unit(&target.join("debug"), "serde", 1, &[]);
    f.backdate(&wt);
    f.sweep(&[f.root.to_str().unwrap()], &IDLE_SCAN);
    assert!(!target.join("debug").exists(), "nested target was kept");
    assert!(wt.exists(), "worktree with an untracked file was removed");
}

#[test]
fn interrupted_removal_in_an_idle_worktree_is_finished_later() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-interrupted");

    f.worktree(&wt);

    let target = cargo_target(&wt.join("service"));
    // Several profiles, because the directory order decides what an unordered removal takes first.
    let profiles = [
        "debug",
        "release",
        "bench",
        "x86_64-unknown-linux-gnu/debug",
    ]
    .map(|name| target.join(name));
    let mut stuck = Vec::new();
    let mut trusted = Vec::new();

    for profile in &profiles {
        let session = profile.join("incremental/app-1/s-1-session");
        let old_layout = profile.join(".fingerprint/serde-1");

        fs::create_dir_all(&old_layout).unwrap();
        fs::create_dir_all(&session).unwrap();

        let unit = cargo_unit(profile, "serde", 1, &[]);

        stuck.extend(stuck_dirs(&session));
        stuck.extend(stuck_dirs(&unit));
        fs::write(session.join("dep-graph.bin"), "x\n").unwrap();
        trusted.extend([
            old_layout,
            unit.join("fingerprint"),
            session.join("dep-graph.bin"),
        ]);
    }

    f.backdate(&wt);
    set_mode(&stuck, 0o555);
    f.sweep_idle();

    for path in trusted {
        assert!(!path.exists(), "cargo trusts {}", path.display());
    }

    for profile in &profiles {
        for marker in [".fingerprint", ".cargo-lock", ".cargo-build-lock"] {
            assert!(
                profile.join(marker).exists(),
                "{marker} of {} went before the rest",
                profile.display()
            );
        }
    }

    assert!(target.join("CACHEDIR.TAG").exists(), "the marker went");
    set_mode(&stuck, 0o755);
    f.backdate(&wt);
    f.sweep_idle();

    for profile in &profiles {
        assert!(!profile.exists(), "{} was kept", profile.display());
    }

    assert!(!target.join("CACHEDIR.TAG").exists(), "the marker was kept");
}

#[test]
fn root_target_with_tracked_files_in_an_idle_worktree_is_kept() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-tracked");

    f.worktree(&wt);

    let profile = cargo_target(&wt).join("debug");
    let tracked = profile.join("notes");
    let unit = cargo_unit(&profile, "serde", 1, &[]);

    fs::write(&tracked, "one\n").unwrap();
    f.git(&wt, &["add", "-f", "target/debug/notes"]);
    f.git(&wt, &["commit", "-q", "-m", "notes"]);
    fs::write(&tracked, "two\n").unwrap();
    f.backdate(&wt);

    assert_eq!(f.sweep_idle(), "", "something was removed");
    assert_eq!(fs::read_to_string(&tracked).unwrap(), "two\n");
    assert!(unit.exists());
}
