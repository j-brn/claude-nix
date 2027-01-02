//! What the jail's unit binds, each entry held from its check on.

use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use host_service::job;

use crate::config::Config;
use crate::exit::fatal;
use crate::held::{Access, Kind, guard, hold, identify, open_path};
use crate::repository::{git_entries, whole_git};
use crate::root::{job_root, overlaps};
use crate::task_binds::TaskBinds;

const IMAGE_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// The directory below home with the configuration that git on the host reads.
pub(crate) const GIT_CONFIG: &str = ".config/git";

/// What a jail is for. A job lacks the read-only mounts that a session has below home, and has no use
/// for the memory of the sessions.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    Session,
    Job,
}

/// The paths below home that no jail may get, as `reserved-paths` lists them, and those that only a
/// job may not get.
pub(crate) fn reserved_paths(purpose: Purpose) -> impl Iterator<Item = &'static str> {
    // Git on the host reads both files, and each alone may be a link, such as into a dotfiles repository.
    let job: &[_] = match purpose {
        Purpose::Session => &[],
        Purpose::Job => &[job::CLAUDE_MEM, ".config/git/config", ".gitconfig"],
    };

    include_str!("reserved-paths")
        .lines()
        .filter(|line| !line.is_empty())
        .chain(job.iter().copied())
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
        let (mut bind, cache_held) = mounts(home, git_root, warn);
        let mut read_only = vec![PathBuf::from("/nix")];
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

        for (enabled, name) in [
            (config.gateway_report, "claude-gateway-report"),
            (config.gh, "claude-gh"),
        ] {
            if enabled && let Some((path, file)) = state_dir(home, name, warn) {
                read_only.push(path.clone());
                held.push((path, file));
            }
        }

        if let Some((path, file)) = state_dir(home, "claude-paste", warn) {
            delete_old_images(&file);
            read_only.push(path.clone());
            held.push((path, file));
        }

        let mut held = identify(held);

        for (path, file) in home_entries(home, git_root) {
            // Apart from the others, since a read-only mount may show a directory bound elsewhere.
            if !held.iter().any(|(other, ..)| *other == path) {
                held.extend(identify(vec![(path.clone(), file)]));
            }

            read_only.push(path);
        }

        Self {
            bind,
            read_only,
            held,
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
        let extra = extra_binds(Purpose::Job, &entries, home, task_root, projects.as_deref());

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

fn mounts(home: &Path, git_root: &Path, warn: bool) -> (Vec<(PathBuf, PathBuf)>, File) {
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

    (bind, file)
}

// Each may be a symlink, and another jail may be able to write a directory on the way, as when
// dotfiles are a repository. So the file it leads to is held.
fn home_entries(home: &Path, git_root: &Path) -> Vec<(PathBuf, File)> {
    [".nix-profile", GIT_CONFIG]
        .map(|name| home.join(name))
        .into_iter()
        .filter(|path| path.exists())
        .map(|path| {
            let Some((real, file)) = fs::canonicalize(&path)
                .ok()
                .and_then(|real| hold(&real).map(|file| (real, file)))
            else {
                fatal(&format!(
                    "{path:?} was replaced while it was checked; launch again."
                ));
            };

            // The jail can write the root, so it could replace a symlink in it on the way.
            if path.starts_with(git_root) && real != path {
                fatal(&format!(
                    "{path:?} is or passes through a symlink inside the session root, which the \
                     jail could replace; launch from another directory."
                ));
            }

            (path, file)
        })
        .collect()
}

/// A directory where the host leaves something for the jails, such as the reports of the gateway or
/// the images of `claude-paste-image`. A session starts without it when it cannot be created or is
/// not a real directory.
fn state_dir(home: &Path, name: &str, warn: bool) -> Option<(PathBuf, File)> {
    let dir = home.join(".local/state").join(name);

    let created = DirBuilder::new().recursive(true).mode(0o700).create(&dir);

    match created.and_then(|()| {
        hold(&dir)
            .filter(|file| file.metadata().is_ok_and(|meta| meta.is_dir()))
            .ok_or_else(|| io::Error::other("is or passes through a symlink, so it is not bound"))
    }) {
        Ok(file) => Some((dir, file)),
        Err(e) => {
            if warn {
                eprintln!("claude-jail: {}: {e}", dir.display());
            }

            None
        }
    }
}

// As claude-paste-image does before it stores another one, since every jail can read them.
fn delete_old_images(dir: &File) {
    let entries = fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()));

    for entry in entries.into_iter().flatten().flatten() {
        // The metadata is that of the entry itself, also for a symlink.
        let old = entry.metadata().is_ok_and(|meta| {
            meta.is_file()
                && meta
                    .modified()
                    .is_ok_and(|time| time.elapsed().is_ok_and(|age| age > IMAGE_AGE))
        });

        if old {
            // Another launch may have deleted it first.
            let _ = fs::remove_file(entry.path());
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
    let extra = extra_binds(Purpose::Session, &entries, home, task_root, projects);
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
    purpose: Purpose,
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
        if let Some(reserved) = reserved_paths(purpose).find(|reserved| {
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

            // A session may get the directory that `~/.config/git` links to.
            if let Some(reserved) = reserved_paths(purpose)
                .filter(|reserved| purpose == Purpose::Job || *reserved != GIT_CONFIG)
                .map(|reserved| home.join(reserved))
                .find(|reserved| real.as_ref().is_none_or(|real| overlaps(real, reserved)))
            {
                refuse(&path, &reserved);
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
            assert!(
                reserved_paths(Purpose::Session).any(|path| path == root),
                "{root}"
            );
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
