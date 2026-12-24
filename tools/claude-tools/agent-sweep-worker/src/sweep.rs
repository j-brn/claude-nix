//! The sweep over the worktrees: what it removes from each and what it reports.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use std::{fs, io};

use crate::checks::{
    can_remove, confined, has_git_below, is_artifact_dir, is_idle, is_owned, is_real_dir, succeeds,
};
use crate::tree::{human, measure, remove_tree};
use crate::worktrees::{Worktree, collect_worktrees, nested, node_modules, profile_dirs};

const CARGO_HOUSEKEEPING: [&str; 3] = ["CACHEDIR.TAG", ".rustc_info.json", "tmp"];

pub(crate) struct Sweep {
    pub(crate) root: PathBuf,
    pub(crate) dry_run: bool,
    pub(crate) busy: Vec<PathBuf>,
    pub(crate) idle: Duration,
    pub(crate) cargo_days: u32,
    pub(crate) branches: Vec<String>,
}

impl Sweep {
    pub(crate) fn run(&self) {
        let worktrees = collect_worktrees(&self.root);

        for worktree in &worktrees {
            match &worktree.admin {
                None => self.main_checkout(&worktree.path, &worktrees),
                Some(admin) if !worktree.locked => {
                    self.linked_worktree(worktree, admin, &worktrees);
                }
                Some(_) => {}
            }
        }
    }

    fn main_checkout(&self, checkout: &Path, worktrees: &[Worktree]) {
        if self.is_busy(checkout, &nested(checkout, worktrees))
            || !checkout.join("Cargo.toml").is_file()
            || !checkout.join("target").is_dir()
        {
            return;
        }

        // Not `cargo sweep`, which a repo's alias can replace.
        let mut cargo = Command::new("cargo-sweep");

        cargo
            .env("CARGO_NET_OFFLINE", "true")
            .env("RUSTC_WRAPPER", "")
            .env("CARGO_BUILD_RUSTC_WRAPPER", "")
            .args(["sweep", "--time", &self.cargo_days.to_string()])
            .arg(checkout);
        confined(&mut cargo, &self.root, &[&checkout.join("target")]);

        self.report(
            checkout,
            &format!("run cargo sweep --time {} in", self.cargo_days),
            measure(&self.root, checkout).ok(),
        );

        if !self.dry_run && !succeeds(cargo.stdin(Stdio::null())) {
            eprintln!("agent-sweep: cargo sweep failed in {}", checkout.display());
        }
    }

    fn linked_worktree(&self, worktree: &Worktree, admin: &Path, worktrees: &[Worktree]) {
        let wt = &worktree.path;

        if !is_owned(wt) {
            return;
        }

        let nested = nested(wt, worktrees);
        // Resolved again, so a path swapped since collection never counts as idle.
        let unchanged = fs::canonicalize(wt).is_ok_and(|real| real == worktree.real);

        if self.is_busy(wt, &nested) || !unchanged || !is_idle(&worktree.real, &nested, self.idle) {
            return;
        }

        let stripped = self.strip_artifacts(wt);

        // Not `git worktree remove`, whose status check would run repo code with root writable.
        if can_remove(&self.root, wt, &worktree.repo, &stripped, &self.branches)
            && self.remove(wt, "remove worktree")
        {
            self.remove(admin, "remove worktree metadata");
        }
    }

    fn is_busy(&self, path: &Path, nested: &[&Path]) -> bool {
        let Ok(real) = fs::canonicalize(path) else {
            return true;
        };

        self.busy.iter().any(|target| {
            target.starts_with(&real) && !nested.iter().any(|n| target.starts_with(n))
        })
    }

    fn strip_artifacts(&self, wt: &Path) -> Vec<PathBuf> {
        let mut stripped = Vec::new();
        let mut strip = |path: PathBuf| {
            if !has_git_below(&path, 1) {
                self.remove(&path, "remove");
                stripped.push(path);
            }
        };
        let target = wt.join("target");

        if is_real_dir(&target) {
            let mut candidates = profile_dirs(&target);

            candidates.extend(
                CARGO_HOUSEKEEPING
                    .iter()
                    .map(|name| target.join(name))
                    .filter(|path| !path.is_symlink()),
            );

            for candidate in candidates {
                if candidate.exists() {
                    strip(candidate);
                }
            }
        }

        let direnv = wt.join(".direnv");

        if is_artifact_dir(&self.root, &direnv, wt) {
            strip(direnv);
        }

        for dir in node_modules(wt) {
            if is_artifact_dir(&self.root, &dir, wt) {
                strip(dir);
            }
        }

        stripped
    }

    fn remove(&self, path: &Path, verb: &str) -> bool {
        let removed = if self.dry_run {
            measure(&self.root, path)
        } else {
            remove_tree(&self.root, path)
        };

        self.report(path, verb, removed.ok());

        if let Err(err) = removed {
            eprintln!("agent-sweep: cannot remove {}: {err}", path.display());
        }

        removed.is_ok()
    }

    fn report(&self, path: &Path, verb: &str, bytes: Option<u64>) {
        let would = if self.dry_run { "would " } else { "" };
        let size = bytes.map_or_else(|| "unknown".to_owned(), human);

        // A closed log must not stop the sweep.
        let _ = writeln!(io::stdout(), "{would}{verb} {} ({size})", path.display());
    }
}
