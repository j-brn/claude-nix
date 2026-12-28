//! What the jail's unit binds, each entry held from its check on.

use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Component, Path, PathBuf};

use host_service::job;

use crate::config::Config;
use crate::exit::fatal;
use crate::held::{Access, Kind, guard, hold, identify, open_path};
use crate::repository::{git_entries, whole_git};
use crate::root::job_root;
use crate::task_binds::TaskBinds;

fn reserved_paths() -> impl Iterator<Item = &'static str> {
    include_str!("reserved-paths")
        .lines()
        .filter(|line| !line.is_empty())
}

/// The paths the jail's unit binds, and the held file behind each checked one.
pub(crate) struct Mounts {
    pub(crate) bind: Vec<(PathBuf, PathBuf)>,
    pub(crate) read_only: Vec<PathBuf>,
    pub(crate) held: Vec<(PathBuf, u64, u64, File)>,
}

impl Mounts {
    pub(crate) fn assemble(
        config: &Config,
        home: &Path,
        git_root: &Path,
        root: File,
        task: TaskBinds,
        warn: bool,
    ) -> Self {
        let (mut bind, mut read_only, cache_held) = mounts(home, git_root, warn);
        let mut held = vec![
            (git_root.to_path_buf(), root),
            (home.join(".cache"), cache_held),
        ];

        for (path, file, access) in held_binds(
            config,
            home,
            git_root,
            task.task_root.as_deref(),
            task.projects.as_deref(),
            task.read_only,
            task.writable,
        ) {
            match access {
                Access::Writable => bind.push((path.clone(), path.clone())),
                Access::ReadOnly => read_only.push(path.clone()),
            }

            held.push((path, file));
        }

        if config.gateway_report
            && let Some((path, file)) = gateway_report(home, warn)
        {
            read_only.push(path.clone());
            held.push((path, file));
        }

        Self {
            bind,
            read_only,
            held: identify(held),
        }
    }

    /// What a job binds: the repository with a read-only `.git`, the jail's cache, the extra paths and
    /// the store.
    pub(crate) fn job(
        config: &Config,
        home: &Path,
        (root, root_file): (&Path, File),
        had_git: bool,
        task_root: Option<&Path>,
    ) -> Self {
        let projects = config
            .projects_dir
            .as_ref()
            .and_then(|dir| fs::canonicalize(dir).ok());
        let (source, cache_file) = guard(home.join(".cache/claude-jail"), Kind::Dir);
        let cache = home.join(".cache");
        let git = whole_git(root);

        // The user approved a job that cannot write to it, and this one could make its own.
        if had_git && git.is_none() {
            fatal("the repository's .git is gone since the approval.");
        }

        let entries: Vec<&str> = config
            .extra_bind_paths
            .iter()
            .map(String::as_str)
            .filter(|entry| job::gets_extra(entry))
            .collect();
        let extra = extra_binds(&entries, home, task_root, projects.as_deref());

        Self {
            bind: [
                (root.to_path_buf(), root.to_path_buf()),
                (source, cache.clone()),
            ]
            .into_iter()
            .chain(extra.iter().map(|(path, _)| (path.clone(), path.clone())))
            .collect(),
            read_only: [PathBuf::from("/nix")]
                .into_iter()
                .chain(git.iter().map(|(path, _)| path.clone()))
                .collect(),
            held: identify(
                [(root.to_path_buf(), root_file), (cache, cache_file)]
                    .into_iter()
                    .chain(git)
                    .chain(extra)
                    .collect(),
            ),
        }
    }
}

fn mounts(
    home: &Path,
    git_root: &Path,
    warn: bool,
) -> (Vec<(PathBuf, PathBuf)>, Vec<PathBuf>, File) {
    let cache = home.join(".cache");

    for dir in [cache.clone(), home.join(".claude")] {
        if let Err(e) = fs::create_dir_all(&dir)
            && warn
        {
            eprintln!("claude-jail: {}: {e}", dir.display());
        }
    }

    let state = home.join(".claude.json");

    if !state.exists()
        && let Err(e) = File::create(&state)
        && warn
    {
        eprintln!("claude-jail: {}: {e}", state.display());
    }

    // Host tools trust what they find in ~/.cache, so the jail gets a cache of its own there.
    let (source, file) = guard(cache.join("claude-jail"), Kind::Dir);
    let mut bind = vec![
        (git_root.to_path_buf(), git_root.to_path_buf()),
        (source, cache),
    ];

    bind.extend(
        [home.join(".claude"), state]
            .into_iter()
            .filter(|path| path.exists())
            .map(|path| (path.clone(), path)),
    );

    let mut read_only = vec![PathBuf::from("/nix")];

    for path in [home.join(".nix-profile"), home.join(".config/git")] {
        if path.exists() {
            read_only.push(path);
        }
    }

    (bind, read_only, file)
}

/// The directory where the gateway leaves its reports for the jails. A session starts without it when
/// it cannot be created or is not a real directory.
fn gateway_report(home: &Path, warn: bool) -> Option<(PathBuf, File)> {
    let report = home.join(".local/state/claude-gateway/report");

    // Its parent holds the account tokens.
    let created = DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&report);

    // The gateway can write that parent, so it could leave a symlink to the tokens here.
    match created.and_then(|()| {
        hold(&report)
            .filter(|file| file.metadata().is_ok_and(|meta| meta.is_dir()))
            .ok_or_else(|| io::Error::other("is or passes through a symlink, so it is not bound"))
    }) {
        Ok(file) => Some((report, file)),
        Err(e) => {
            if warn {
                eprintln!("claude-jail: {}: {e}", report.display());
            }

            None
        }
    }
}

fn held_binds(
    config: &Config,
    home: &Path,
    git_root: &Path,
    task_root: Option<&Path>,
    projects: Option<&Path>,
    read_only_entries: Vec<(PathBuf, File)>,
    writable: Vec<(PathBuf, File)>,
) -> Vec<(PathBuf, File, Access)> {
    // Child out directories may hold repositories the host's git uses as well.
    let guarded: Vec<_> = git_entries(git_root)
        .into_iter()
        .chain(
            writable
                .iter()
                .filter(|(_, file)| file.metadata().is_ok_and(|meta| meta.is_dir()))
                .flat_map(|(path, _)| git_entries(path)),
        )
        .chain(claude_entries(home))
        .collect();
    let entries: Vec<&str> = config.extra_bind_paths.iter().map(String::as_str).collect();
    let extra = extra_binds(&entries, home, task_root, projects);
    let tagged = |access| move |(path, file)| (path, file, access);

    guarded
        .into_iter()
        .chain(extra.into_iter().map(tagged(Access::Writable)))
        .chain(read_only_entries.into_iter().map(tagged(Access::ReadOnly)))
        .chain(writable.into_iter().map(tagged(Access::Writable)))
        .collect()
}

// These would carry hooks, instructions and plugins into later sessions.
fn claude_entries(home: &Path) -> Vec<(PathBuf, File, Access)> {
    let claude = home.join(".claude");

    [
        // Under PrivatePIDs the IDE's PID looks dead, so Claude Code would delete its lock files as stale.
        ("ide", Kind::Dir, Access::ReadOnly),
        ("settings.json", Kind::File, Access::ReadOnly),
        ("CLAUDE.md", Kind::File, Access::ReadOnly),
        ("agents", Kind::Dir, Access::ReadOnly),
        ("skills", Kind::Dir, Access::ReadOnly),
        ("rules", Kind::Dir, Access::ReadOnly),
        ("commands", Kind::Dir, Access::ReadOnly),
        ("output-styles", Kind::Dir, Access::ReadOnly),
        ("workflows", Kind::Dir, Access::ReadOnly),
        ("monitors", Kind::Dir, Access::ReadOnly),
        ("hooks", Kind::Dir, Access::ReadOnly),
        ("plugins", Kind::Dir, Access::ReadOnly),
        ("plugins/data", Kind::Dir, Access::Writable),
    ]
    .map(|(name, kind, access)| {
        let (path, file) = guard(claude.join(name), kind);

        (path, file, access)
    })
    .into()
}

fn extra_binds(
    entries: &[&str],
    home: &Path,
    task_root: Option<&Path>,
    projects: Option<&Path>,
) -> Vec<(PathBuf, File)> {
    let refuse = |path: &Path, other: &Path| -> ! {
        fatal(&format!(
            "refusing to bind {path:?}, since it is, contains or lies below {other:?}."
        ))
    };

    let jobs = job_root(home);

    for entry in entries {
        if let Some(reserved) = reserved_paths().find(|reserved| {
            Path::new(entry).starts_with(reserved) || Path::new(reserved).starts_with(entry)
        }) {
            refuse(&home.join(entry), &home.join(reserved));
        }
    }

    entries
        .iter()
        .map(|entry| {
            let path = home.join(entry);

            let Some(file) = walk(home, Path::new(entry)) else {
                fatal(&format!(
                    "extraBindPaths entry {path:?} is or passes through a symlink, is not a \
                     directory or cannot be created."
                ));
            };
            let real = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok();

            if let Some(other) = [task_root, projects, Some(&jobs)]
                .into_iter()
                .flatten()
                .find(|other| {
                    real.as_ref()
                        .is_none_or(|real| real.starts_with(other) || other.starts_with(real))
                })
            {
                refuse(&path, other);
            }

            (path, file)
        })
        .collect()
}

// A jail that can write a parent of an entry could swap a component for a symlink.
fn walk(home: &Path, entry: &Path) -> Option<File> {
    if entry.components().next().is_none()
        || !entry
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }

    entry
        .components()
        .try_fold(File::open(home).ok()?, |dir, part| {
            let path = Path::new(&format!("/proc/self/fd/{}", dir.as_raw_fd())).join(part);
            // An existing directory is fine and the open below catches every other failure.
            let _ = fs::create_dir(&path);

            open_path(&path).filter(|file| file.metadata().is_ok_and(|meta| meta.is_dir()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, symlink};
    use std::{env, process};

    use host_service::task;

    #[test]
    fn the_task_root_and_the_job_root_are_reserved() {
        for root in [task::ROOT, job::ROOT] {
            assert!(reserved_paths().any(|path| path == root), "{root}");
        }
    }

    #[test]
    fn walks_to_a_directory_without_following_a_symlink() {
        let dir = fs::canonicalize(env::temp_dir())
            .unwrap()
            .join(format!("claude-jail-walk-{}", process::id()));
        let ino =
            |path: &str| walk(&dir, Path::new(path)).map(|file| file.metadata().unwrap().ino());

        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("real")).unwrap();
        fs::write(dir.join("file"), "").unwrap();
        symlink(dir.join("real"), dir.join("link")).unwrap();

        for bad in ["", ".", "..", "a/../b", "/abs"] {
            assert!(walk(&dir, Path::new(bad)).is_none(), "{bad:?}");
        }

        let walked = ["new/sub", "link", "link/sub", "file"].map(ino);
        let created = fs::metadata(dir.join("new/sub"))
            .ok()
            .map(|meta| meta.ino());
        let through_link = dir.join("real/sub").exists();

        fs::remove_dir_all(&dir).unwrap();
        assert!(created.is_some());
        assert_eq!(walked, [created, None, None, None]);
        assert!(!through_link);
    }
}
