use std::fs;

use crate::fixture::{Fixture, SCAN_DONE, cargo_profile_dir, real};

#[test]
fn clean_merged_idle_worktree_is_removed() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-clean");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.backdate(&wt);
    f.sweep_idle();
    assert!(!wt.exists(), "clean merged idle worktree not removed");
    assert!(
        !f.repo.join(".git/worktrees/wt-clean").exists(),
        "removed worktree kept its metadata"
    );
}

#[test]
fn dirty_worktree_keeps_sources_and_loses_cargo_output() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-dirty");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    fs::write(wt.join("README"), "one\nchanged\n").unwrap();
    f.backdate(&wt);
    f.sweep_idle();
    assert!(wt.is_dir(), "dirty worktree was removed");
    assert!(
        !wt.join("target/debug").exists(),
        "dirty worktree kept its cargo profile dir"
    );
    assert!(
        fs::read_to_string(wt.join("README"))
            .unwrap()
            .contains("changed"),
        "dirty worktree lost its change"
    );
}

#[test]
fn ignored_non_artifact_file_keeps_the_worktree() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-env");

    f.worktree(&wt);
    fs::write(wt.join(".env"), "SECRET=1\n").unwrap();
    f.backdate(&wt);
    f.sweep_idle();
    assert!(wt.is_dir(), "env worktree was removed");
    assert!(wt.join(".env").exists(), ".env was deleted");
}

#[test]
fn recently_modified_worktree_is_untouched() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-recent");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.sweep_idle();
    assert!(
        wt.join("target/debug").exists(),
        "recent worktree's cargo profile dir was stripped"
    );
    assert!(wt.is_dir(), "recent worktree was removed");
}

#[test]
fn worktree_with_a_live_cwd_is_untouched() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-busy");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.backdate(&wt);
    f.sweep_with(&[&real(&wt), SCAN_DONE]);
    assert!(
        wt.join("target/debug").exists(),
        "busy worktree's cargo profile dir was stripped"
    );
}

#[test]
fn locked_worktree_is_untouched() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-locked");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.backdate(&wt);
    f.git(&f.repo, &["worktree", "lock", wt.to_str().unwrap()]);
    f.sweep_idle();
    assert!(wt.is_dir(), "locked worktree was removed");
    assert!(
        wt.join("target/debug").exists(),
        "locked worktree's cargo profile dir was stripped"
    );
}

#[test]
fn active_nested_worktree_does_not_block_its_sibling() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-active-nested");
    let inner = wt.join("target/inner2");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.worktree(&inner);
    f.backdate(&wt);
    fs::write(inner.join("README"), "fresh\n").unwrap();
    f.sweep_idle();
    assert!(
        !wt.join("target/debug").exists(),
        "sibling profile dir not stripped despite nested activity"
    );
    assert!(
        inner.join(".git").exists(),
        "nested active worktree was lost"
    );
}

#[test]
fn worktree_with_an_open_fd_is_untouched() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-fd-busy");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.backdate(&wt);
    f.sweep_with(&[&real(&wt.join("target/debug/binary")), SCAN_DONE]);
    assert!(
        wt.join("target/debug").exists(),
        "fd-busy worktree's cargo profile dir was stripped"
    );
}

#[test]
fn worktree_with_only_cargo_output_is_removed() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-cargo-only");
    let target = wt.join("target");

    f.worktree(&wt);
    cargo_profile_dir(&target.join("debug"));
    fs::write(
        target.join("CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
    fs::write(target.join(".rustc_info.json"), "{}\n").unwrap();
    fs::create_dir_all(target.join("tmp")).unwrap();
    fs::write(target.join("tmp/scratch"), "x\n").unwrap();
    f.backdate(&wt);
    f.sweep_idle();
    assert!(
        !wt.exists(),
        "worktree with only cargo output (incl. housekeeping files) was not removed"
    );
}

#[test]
fn worktrees_outside_root_are_left_alone() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let gone = f.base.join("wt-outside-gone");
    let outside = f.base.join("wt-outside");

    f.worktree(&gone);
    fs::remove_dir_all(&gone).unwrap();
    f.worktree(&outside);
    cargo_profile_dir(&outside.join("target/debug"));
    f.backdate(&outside);
    f.sweep_idle();
    assert!(
        f.repo.join(".git/worktrees/wt-outside-gone").is_dir(),
        "metadata of a worktree outside ROOT was pruned"
    );
    assert!(
        outside.join("target/debug").exists(),
        "worktree outside ROOT was touched"
    );
}

#[test]
fn deleted_suffix_in_the_scan_still_blocks() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-deleted-fd");
    let binary = wt.join("target/debug/binary");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.backdate(&wt);
    f.sweep_with(&[&format!("{} (deleted)", real(&wt)), SCAN_DONE]);
    assert!(
        binary.exists(),
        "a scan entry ending in \" (deleted)\" did not block its worktree"
    );
}

#[test]
fn busy_nested_worktree_does_not_block_its_parent() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-parent");
    let inner = wt.join("target/inner");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    f.worktree(&inner);
    cargo_profile_dir(&inner.join("target/debug"));
    f.backdate(&wt);
    f.sweep_with(&[&real(&inner), SCAN_DONE]);
    assert!(
        !wt.join("target/debug").exists(),
        "a busy nested worktree kept its parent from being stripped"
    );
    assert!(
        inner.join("target/debug").exists(),
        "busy nested worktree was stripped"
    );
    assert!(wt.is_dir(), "parent of a nested worktree was removed");
}
