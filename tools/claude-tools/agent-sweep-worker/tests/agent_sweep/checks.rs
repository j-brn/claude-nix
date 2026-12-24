use std::fs;

use crate::fixture::{Fixture, cargo_profile_dir};

#[test]
fn broken_gitdir_is_untouched() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-broken");

    f.worktree(&wt);
    cargo_profile_dir(&wt.join("target/debug"));
    fs::write(
        wt.join(".git"),
        format!("gitdir: {}/home/nonexistent-gitdir\n", f.base.display()),
    )
    .unwrap();
    f.backdate(&wt);
    f.sweep_idle();
    assert!(
        wt.join("target/debug").exists(),
        "worktree whose .git does not point back was touched"
    );
}

#[test]
fn forged_gitdir_is_skipped() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let decoy = f.root.join("decoy");
    let victim = f.root.join("victim");

    f.worktree(&decoy);
    fs::remove_dir_all(&decoy).unwrap();
    f.git(&f.root, &["init", "-q", "victim"]);
    cargo_profile_dir(&victim.join("target/debug"));
    fs::write(
        f.repo.join(".git/worktrees/decoy/gitdir"),
        format!("{}/.git\n", victim.display()),
    )
    .unwrap();
    f.backdate(&victim);
    f.sweep_idle();
    assert!(
        victim.join("target/debug").exists(),
        "another checkout passed off by a forged gitdir was stripped"
    );
}

#[test]
fn planted_filter_cannot_write_into_another_repo() {
    let Some(f) = Fixture::new() else {
        return;
    };
    let wt = f.root.join("wt-filter");
    let other = f.root.join("other");
    let ran = f.base.join("filter-ran");

    f.worktree(&wt);
    fs::create_dir_all(&other).unwrap();
    f.git(
        &f.repo,
        &[
            "config",
            "filter.x.clean",
            &format!(
                "touch '{}'; touch '{}/planted' 2>/dev/null; cat",
                ran.display(),
                other.display()
            ),
        ],
    );
    fs::write(f.repo.join(".git/info/attributes"), "* filter=x\n").unwrap();
    f.backdate(&wt);
    f.sweep_idle();
    assert!(ran.exists(), "the clean filter never ran");
    assert!(
        !other.join("planted").exists(),
        "a probe's clean filter wrote into another repo"
    );
}
