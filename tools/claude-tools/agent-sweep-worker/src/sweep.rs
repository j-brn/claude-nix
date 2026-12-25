//! The sweep over the worktrees: what it removes from each and what it reports.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use std::{fs, io};

use crate::build_output::{
    CARGO_HOUSEKEEPING, LockedProfiles, cargo_targets, profile_dirs, profile_removal_order,
};
use crate::checks::{can_remove, confined, has_git_below, is_artifact_dir, is_idle, is_owned, run};
use crate::scan::Busy;
use crate::tree::{human, measure, remove_in_order};
use crate::worktrees::{Worktree, collect_worktrees, nested, node_modules};

const CARGO_SWEEP_TIME_LIMIT: Duration = Duration::from_secs(5 * 60);

pub(crate) struct Sweep {
    pub(crate) root: PathBuf,
    pub(crate) dry_run: bool,
    pub(crate) busy: Busy,
    pub(crate) idle: Duration,
    pub(crate) cargo_days: u32,
    pub(crate) branches: Vec<String>,
}

impl Sweep {
    pub(crate) fn run(&self) {
        let worktrees = collect_worktrees(&self.root);
        let mut skipped: Vec<&Path> = Vec::new();

        for worktree in &worktrees {
            if skipped.contains(&worktree.repo.as_path()) {
                continue;
            }

            let swept = match &worktree.admin {
                None => self.main_checkout(&worktree.path, &worktrees),
                Some(admin) if !worktree.locked => {
                    self.linked_worktree(worktree, admin, &worktrees)
                }
                Some(_) => Ok(()),
            };

            if let Err(err) = swept {
                eprintln!("agent-sweep: skipped {}: {err}", worktree.repo.display());
                skipped.push(&worktree.repo);
            }
        }
    }

    fn main_checkout(&self, checkout: &Path, worktrees: &[Worktree]) -> io::Result<()> {
        if self.is_busy(checkout, &nested(checkout, worktrees)) {
            return Ok(());
        }

        for target in cargo_targets(&self.root, checkout)? {
            let size = measure(&self.root, &target).ok();

            match LockedProfiles::lock(&self.root, &target) {
                Ok(Some(profiles)) => self.cargo_target(&target, size, &profiles),
                Ok(None) => {}
                Err(err) => eprintln!("agent-sweep: cannot lock cargo's output: {err:#}"),
            }
        }

        Ok(())
    }

    fn cargo_target(&self, target: &Path, size: Option<u64>, profiles: &LockedProfiles) {
        self.cargo_sweep(target, size);

        // cargo-sweep 0.8 finds no units of cargo 1.100 and later, and leaves incremental data.
        let age = Duration::from_secs(u64::from(self.cargo_days) * 24 * 60 * 60);

        for unused in [profiles.unused_units(age), profiles.unused_incremental(age)] {
            match unused {
                Ok(unused) => {
                    for dir in unused.iter().filter(|dir| !has_git_below(&dir.path, 1)) {
                        self.remove_in_order(&dir.path, "remove", &dir.first);
                    }
                }
                Err(err) => eprintln!("agent-sweep: cannot read cargo's output: {err:#}"),
            }
        }
    }

    fn cargo_sweep(&self, target: &Path, size: Option<u64>) {
        let project = target.parent().unwrap_or(target);
        // Not `cargo sweep`, which a repo's alias can replace.
        let mut cargo = Command::new("cargo-sweep");

        cargo
            .env("CARGO_NET_OFFLINE", "true")
            .env("RUSTC_WRAPPER", "")
            .env("CARGO_BUILD_RUSTC_WRAPPER", "")
            .args(["sweep", "--time", &self.cargo_days.to_string()])
            .arg(project);
        confined(&mut cargo, &self.root, &[target]);

        self.report(
            project,
            &format!("run cargo sweep --time {} in", self.cargo_days),
            size,
        );

        if self.dry_run {
            return;
        }

        match run(cargo.stdin(Stdio::null()), CARGO_SWEEP_TIME_LIMIT, 0) {
            Ok(output) if output.status.success() => {}
            Ok(_) => eprintln!("agent-sweep: cargo sweep failed in {}", project.display()),
            Err(err) => eprintln!(
                "agent-sweep: cargo sweep failed in {}: {err}",
                project.display()
            ),
        }
    }

    fn linked_worktree(
        &self,
        worktree: &Worktree,
        admin: &Path,
        worktrees: &[Worktree],
    ) -> io::Result<()> {
        let wt = &worktree.path;

        if !is_owned(wt) {
            return Ok(());
        }

        let nested = nested(wt, worktrees);
        // Resolved again, so a path swapped since collection never counts as idle.
        let unchanged = fs::canonicalize(wt).is_ok_and(|real| real == worktree.real);

        if self.is_busy(wt, &nested) || !unchanged || !is_idle(&worktree.real, &nested, self.idle) {
            return Ok(());
        }

        let stripped = self.strip_artifacts(wt)?;

        // Not `git worktree remove`, whose status check would run repo code with root writable.
        if can_remove(&self.root, wt, &worktree.repo, &stripped, &self.branches)?
            && self.remove(wt, "remove worktree")
        {
            self.remove(admin, "remove worktree metadata");
        }

        Ok(())
    }

    fn is_busy(&self, path: &Path, nested: &[&Path]) -> bool {
        let Ok(real) = fs::canonicalize(path) else {
            return true;
        };

        let Busy { paths, jobs } = &self.busy;

        paths.iter().chain(jobs).any(|target| {
            target.starts_with(&real) && !nested.iter().any(|n| target.starts_with(n))
        }) || jobs.iter().any(|root| real.starts_with(root))
    }

    fn strip_artifacts(&self, wt: &Path) -> io::Result<Vec<PathBuf>> {
        let mut stripped = Vec::new();
        let mut targets = cargo_targets(&self.root, wt)?;
        let target = wt.join("target");

        if !targets.contains(&target) && is_artifact_dir(&self.root, &target, wt)? {
            targets.push(target);
        }

        for target in targets {
            stripped.extend(self.strip_target(&target));
        }

        for dir in [wt.join(".direnv")].into_iter().chain(node_modules(wt)) {
            if is_artifact_dir(&self.root, &dir, wt)? && self.strip(&dir, &[]) {
                stripped.push(dir);
            }
        }

        Ok(stripped)
    }

    fn strip_target(&self, target: &Path) -> Vec<PathBuf> {
        let profiles = profile_dirs(target);
        let mut stripped = Vec::new();

        for profile in &profiles {
            match profile_removal_order(profile) {
                Ok(first) if self.strip(profile, &first) => stripped.push(profile.clone()),
                Ok(_) => {}
                Err(err) => eprintln!("agent-sweep: cannot read cargo's output: {err:#}"),
            }
        }

        // The next run needs these files to find the target directory of a profile left over.
        if stripped.len() == profiles.len() {
            stripped.extend(
                CARGO_HOUSEKEEPING
                    .iter()
                    .map(|name| target.join(name))
                    .filter(|path| !path.is_symlink() && path.exists() && self.strip(path, &[])),
            );
        }

        stripped
    }

    fn strip(&self, path: &Path, first: &[PathBuf]) -> bool {
        !has_git_below(path, 1) && self.remove_in_order(path, "remove", first)
    }

    fn remove(&self, path: &Path, verb: &str) -> bool {
        self.remove_in_order(path, verb, &[])
    }

    fn remove_in_order(&self, path: &Path, verb: &str, first: &[PathBuf]) -> bool {
        let removed = if self.dry_run {
            measure(&self.root, path)
        } else {
            remove_in_order(&self.root, path, first)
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
