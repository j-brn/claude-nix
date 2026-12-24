use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use nix::fcntl::{Flock, FlockArg};

use crate::fixture::{
    Fixture, IDLE_SCAN, SCAN_DONE, add_fingerprint, cargo_profile_dir, cargo_unit, real, set_mode,
    stuck_dirs,
};

// Written by cargo 1.100.0 for the build script of serde and for the run of that script.
const CARGO_HASH: &str = "770c8b0d747da81f";
const CARGO_FINGERPRINT: &str = r#"{"rustc":11737623458920527833,"features":"","declared_features":"","target":0,"profile":0,"path":0,"deps":[[10906402600214287920,"build_script_build",false,2281211148660051063]],"local":[{"RerunIfChanged":{"output":"debug/build/serde/e56ded736edda304/run/stdout","paths":["build.rs"]}}],"rustflags":[],"config":0,"compile_kind":0}"#;

fn touch(unit: &Path) {
    fs::write(unit.join("out/artifact"), "rebuilt\n").unwrap();
}

#[test]
fn only_units_no_recent_build_needs_are_removed() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let host = f.repo.join("target/debug");
    let cross = f.repo.join("target/x86_64-unknown-linux-gnu/debug");
    let unused = cargo_unit(&host, "serde", 1, &[]);
    let unused_parent = cargo_unit(&host, "app", 2, &[1, 3]);
    let transitive = cargo_unit(&host, "syn", 3, &[]);
    let proc_macro = cargo_unit(&host, "derive", 4, &[3]);
    let recent = cargo_unit(&cross, "app", 5, &[4]);

    f.backdate_target();
    touch(&recent);

    let run = f.sweep_old_output(&["--dry-run"], &IDLE_SCAN);

    assert!(
        run.stdout
            .contains(&format!("would remove {} (", unused.display())),
        "{}",
        run.stdout
    );
    assert!(unused.exists(), "dry-run removed a unit");

    f.sweep_old_output(&[], &[&real(&f.repo), SCAN_DONE]);
    assert!(unused.exists(), "busy main checkout lost a unit");

    f.sweep_old_output(&[], &IDLE_SCAN);

    for unit in [unused, unused_parent] {
        assert!(!unit.exists(), "{} was kept", unit.display());
    }

    for unit in [transitive, proc_macro, recent] {
        assert!(unit.exists(), "{} was removed", unit.display());
    }
}

#[test]
fn old_layout_and_repositories_in_build_are_kept() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let profile = f.repo.join("target/debug");
    let checkout = cargo_unit(&profile, "native", 1, &[]).join("out/source/.git");
    let out_dir = profile.join("build/native-0123456789abcdef/out");

    fs::create_dir_all(&checkout).unwrap();
    fs::create_dir_all(out_dir.join("fingerprint")).unwrap();
    f.backdate_target();
    f.sweep_old_output(&[], &IDLE_SCAN);
    assert!(checkout.exists(), "unit with a repository was removed");
    assert!(
        out_dir.exists(),
        "output of a build script in the old layout was removed"
    );
}

#[test]
fn hash_and_fingerprint_that_cargo_wrote_match() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let profile = f.repo.join("target/debug");
    let script = cargo_unit(&profile, "serde", 1, &[]);
    let unused = cargo_unit(&profile, "serde", 2, &[]);
    let run = cargo_unit(&profile, "serde", 3, &[]);

    fs::write(script.join("fingerprint/lib"), CARGO_HASH).unwrap();
    f.backdate_target();
    fs::write(run.join("fingerprint/lib.json"), CARGO_FINGERPRINT).unwrap();
    f.sweep_old_output(&[], &IDLE_SCAN);
    assert!(script.exists(), "the unit a recent one needs was removed");
    assert!(!unused.exists(), "unused unit was kept");
}

#[test]
fn target_that_cargo_has_locked_is_kept() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let profile = f.repo.join("target/debug");
    let unit = cargo_unit(&profile, "serde", 1, &[]);

    f.backdate_target();

    for name in [".cargo-lock", ".cargo-build-lock"] {
        let file = File::open(profile.join(name)).unwrap();
        let lock = Flock::lock(file, FlockArg::LockShared).unwrap();
        let run = f.sweep_old_output(&[], &IDLE_SCAN);

        assert!(unit.exists(), "removed a unit while {name} was held");
        assert!(!f.base.join("cargo.log").exists(), "cargo-sweep ran");
        assert_eq!((run.stdout.as_str(), run.stderr.as_str()), ("", ""));
        drop(lock);
    }

    f.sweep_old_output(&[], &IDLE_SCAN);
    assert!(!unit.exists(), "unused unit was kept");
    assert_eq!(
        fs::read_to_string(f.base.join("lock.log")).unwrap(),
        "1\n1\n",
        "cargo could build while cargo-sweep ran"
    );
}

#[test]
fn units_are_removed_when_cargo_sweep_cannot_run() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let unit = cargo_unit(&f.repo.join("target/debug"), "serde", 1, &[]);

    fs::write(f.base.join("bin/cargo-sweep"), "#!/nonexistent\n").unwrap();
    f.backdate_target();

    let run = f.sweep_old_output(&[], &IDLE_SCAN);

    assert!(
        run.stderr
            .contains(&format!("cargo sweep failed in {}: ", f.repo.display())),
        "{}",
        run.stderr
    );
    assert!(!unit.exists(), "unused unit was kept");
}

#[test]
fn unit_with_several_fingerprints_is_used_when_one_of_them_is() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let profile = f.repo.join("target/debug");
    let needed = cargo_unit(&profile, "docs", 1, &[]);
    let dep_of_other = cargo_unit(&profile, "syn", 3, &[]);
    let unneeded = cargo_unit(&profile, "docs", 4, &[]);
    let recent = cargo_unit(&profile, "app", 6, &[]);

    add_fingerprint(&needed, "bin", 2, &[3]);
    add_fingerprint(&unneeded, "bin", 5, &[]);
    add_fingerprint(&recent, "bin", 7, &[1]);
    f.backdate_target();
    touch(&recent);
    f.sweep_old_output(&[], &IDLE_SCAN);

    for unit in [needed, dep_of_other, recent] {
        assert!(unit.exists(), "{} was removed", unit.display());
    }

    assert!(!unneeded.exists(), "unused unit was kept");
}

#[test]
fn unreadable_fingerprint_of_a_used_unit_keeps_all_units() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let profile = f.repo.join("target/debug");
    let old = cargo_unit(&profile, "serde", 1, &[]);
    let recent = cargo_unit(&profile, "app", 2, &[]).join("fingerprint/lib.json");
    let locked = profile.join("build/locked");

    f.backdate_target();
    fs::write(&recent, "{}").unwrap();

    let run = f.sweep_old_output(&[], &IDLE_SCAN);

    assert!(old.exists(), "removed a unit without knowing the used ones");
    assert!(
        run.stderr.contains(&recent.display().to_string()),
        "{}",
        run.stderr
    );

    fs::write(&recent, r#"{"deps":[]}"#).unwrap();
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

    let run = f.sweep_old_output(&[], &IDLE_SCAN);

    assert!(old.exists(), "removed a unit despite an unreadable package");
    assert!(run.stderr.contains("build/locked"), "{}", run.stderr);
}

#[test]
fn units_of_an_interrupted_build_do_not_stop_the_sweep() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let profile = f.repo.join("target/debug");
    let old = cargo_unit(&profile, "serde", 1, &[]);
    let bad_hash = cargo_unit(&profile, "syn", 2, &[]);
    let emptied = cargo_unit(&profile, "quote", 3, &[]);
    let half_removed = cargo_unit(&profile, "libc", 4, &[]);
    let interrupted = cargo_unit(&profile, "app", 5, &[]);

    fs::write(bad_hash.join("fingerprint/lib"), "not a hash").unwrap();
    fs::write(emptied.join("fingerprint/lib"), "").unwrap();
    fs::remove_dir_all(half_removed.join("fingerprint")).unwrap();
    f.backdate_target();
    fs::remove_file(interrupted.join("fingerprint/lib.json")).unwrap();

    let run = f.sweep_old_output(&[], &IDLE_SCAN);

    for unit in [old, emptied, half_removed] {
        assert!(!unit.exists(), "{} was kept", unit.display());
    }

    assert!(bad_hash.exists(), "removed a unit it could not identify");
    assert!(interrupted.exists(), "removed a recent unit");
    assert!(
        run.stderr.contains("syn/0000000000000002/fingerprint/lib"),
        "{}",
        run.stderr
    );
}

#[test]
fn too_many_bytes_of_fingerprints_keep_all_units() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let profile = f.repo.join("target/debug");
    let old = cargo_unit(&profile, "serde", 100, &[]);
    let large = f.repo.join("target/large.json");

    f.backdate_target();
    fs::write(
        &large,
        r#"{"deps":[]}"#.to_owned() + &" ".repeat((1 << 20) - 11),
    )
    .unwrap();

    for hash in 0..65 {
        let json = cargo_unit(&profile, "app", hash, &[]).join("fingerprint/lib.json");

        fs::remove_file(&json).unwrap();
        fs::hard_link(&large, &json).unwrap();
    }

    let run = f.sweep_old_output(&[], &IDLE_SCAN);

    assert!(old.exists(), "removed a unit despite the limit");
    assert!(run.stderr.contains("too many bytes"), "{}", run.stderr);
}

#[test]
fn unit_whose_removal_failed_loses_its_fingerprint_and_goes_later() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let unit = cargo_unit(&f.repo.join("target/debug"), "serde", 1, &[]);
    let stuck = stuck_dirs(&unit);

    f.backdate_target();
    set_mode(&stuck, 0o555);
    f.sweep_old_output(&[], &IDLE_SCAN);
    assert!(unit.exists(), "the removal did not fail");
    assert!(!unit.join("fingerprint").exists(), "cargo trusts the rest");

    set_mode(&stuck, 0o755);
    f.backdate_target();
    f.sweep_old_output(&[], &IDLE_SCAN);
    assert!(!unit.exists(), "the rest of the unit was kept");
}

#[test]
fn incremental_data_goes_unless_a_recent_build_wrote_it() {
    let Some(f) = Fixture::main_checkout() else {
        return;
    };
    let old_layout = f.repo.join("target/release");
    let new_layout = f.repo.join("target/debug");
    let crate_dir = |profile: &Path, name: &str| {
        let dir = profile.join("incremental").join(name);

        fs::create_dir_all(dir.join("s-1-session")).unwrap();
        fs::write(dir.join("s-1-session/dep-graph.bin"), "x\n").unwrap();
        fs::write(dir.join("s-1-session/query-cache.bin"), "x\n").unwrap();

        dir
    };

    cargo_unit(&new_layout, "app", 1, &[]);
    cargo_profile_dir(&old_layout);
    fs::write(old_layout.join(".cargo-lock"), "").unwrap();

    let old = [&old_layout, &new_layout].map(|profile| crate_dir(profile, "app-1"));
    let recent = [&old_layout, &new_layout].map(|profile| crate_dir(profile, "app-2"));
    let repository = crate_dir(&new_layout, "app-3");
    let stuck = crate_dir(&new_layout, "app-4");

    fs::create_dir(repository.join("s-1-session/.git")).unwrap();
    fs::create_dir(stuck.join("s-1-session/locked")).unwrap();
    fs::write(stuck.join("s-1-session/locked/file"), "x\n").unwrap();
    f.backdate_target();
    fs::set_permissions(
        stuck.join("s-1-session/locked"),
        fs::Permissions::from_mode(0o555),
    )
    .unwrap();

    for dir in &recent {
        fs::write(dir.join("s-1-session/dep-graph.bin"), "new\n").unwrap();
    }

    let run = f.sweep_old_output(&["--dry-run"], &IDLE_SCAN);

    for dir in &old {
        assert!(dir.exists(), "dry-run removed incremental data");
        assert!(run.stdout.contains(&dir.display().to_string()));
    }

    f.sweep_old_output(&[], &IDLE_SCAN);

    for dir in &old {
        assert!(!dir.exists(), "{} was kept", dir.display());
    }

    for dir in &recent {
        assert!(dir.exists(), "{} was removed", dir.display());
    }

    assert!(repository.exists(), "removed a repository");
    assert!(stuck.join("s-1-session/locked/file").exists());
    assert!(
        !stuck.join("s-1-session/dep-graph.bin").exists(),
        "rustc would load half of the incremental data"
    );
}
