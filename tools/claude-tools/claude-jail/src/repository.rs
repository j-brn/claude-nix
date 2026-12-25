//! The entries of a repository that the jail may not change.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use crate::exit::fatal;
use crate::held::{Access, Kind, create, guard};

const MAX_WORKTREES: usize = 256;

// Git takes the config and hooks from the directory a commondir names, so the file must name the
// directory git itself would use.
fn pinned(path: PathBuf, common: &str, old: Option<&str>) -> (PathBuf, File) {
    // An existing file is fine and guard catches every other failure.
    if let Some(mut file) = create(&path, Kind::File) {
        let _ = writeln!(file, "{common}");
    }
    let (path, file) = guard(path, Kind::File);
    let mut content = String::new();

    // The O_PATH fd cannot be read, but its /proc link opens the same inode again.
    if let Err(e) = File::open(format!("/proc/self/fd/{}", file.as_raw_fd()))
        .and_then(|reopened| reopened.take(4096).read_to_string(&mut content))
    {
        fatal(&format!("cannot read {path:?}: {e}."));
    }

    let content = content.strip_suffix('\n').unwrap_or(&content);

    if old == Some(content) {
        // In place, so other jails of the repository keep their bind of this inode and readers
        // see the old content, a prefix of the new one, or the new one.
        if let Err(e) = OpenOptions::new()
            .write(true)
            .open(format!("/proc/self/fd/{}", file.as_raw_fd()))
            .and_then(|mut reopened| reopened.write_all(format!("{common}\n").as_bytes()))
        {
            println!(
                "Warning: cannot rewrite {path:?} to {common:?}: {e}; write it there by hand."
            );
        }
    } else if content != common {
        fatal(&format!(
            "{path:?} must contain {common:?}, as git writes it, and does not; check which \
             directory it names and restore it."
        ));
    }

    (path, file)
}

// Host git runs what the repository's config and hooks name, so the jail must not write them. Each
// directory down to one is its own mount, so the jail cannot replace it with its own directory.
pub(crate) fn git_entries(repo: &Path) -> Vec<(PathBuf, File, Access)> {
    let git = repo.join(".git");
    let meta = match git.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Vec::new(),
        meta => meta
            .ok()
            .filter(|meta| host_service::is_repository(repo, meta))
            .unwrap_or_else(|| {
                fatal(&format!(
                    "{git:?} is not a repository: it needs a HEAD and your ownership, or must be \
                     a gitdir file; repair or remove it."
                ))
            }),
    };
    let read_only = |(path, file): (PathBuf, File)| (path, file, Access::ReadOnly);
    let writable = |(path, file): (PathBuf, File)| (path, file, Access::Writable);

    if meta.is_file() {
        return vec![read_only(guard(git, Kind::File))];
    }

    let mut entries = vec![
        writable(guard(git.clone(), Kind::Dir)),
        read_only(guard(git.join("config"), Kind::File)),
        read_only(guard(git.join("config.worktree"), Kind::File)),
        read_only(guard(git.join("hooks"), Kind::Dir)),
        // libgit2 calls a path relative only when it starts with "./" or "../", so it reads the
        // "." older launchers wrote as its working directory.
        read_only(pinned(git.join("commondir"), "./", Some("."))),
    ];
    let worktrees = git.join("worktrees");

    if worktrees.symlink_metadata().is_ok() {
        entries.push(writable(guard(worktrees.clone(), Kind::Dir)));

        let dirs = subdirs(&worktrees);

        // Each one adds three binds to the unit's arguments and three held fds.
        if dirs.len() > MAX_WORKTREES {
            fatal(&format!(
                "{worktrees:?} holds more than {MAX_WORKTREES} worktrees; prune stale ones outside \
                 the jail."
            ));
        }

        for dir in dirs {
            entries.extend([
                writable(guard(dir.clone(), Kind::Dir)),
                read_only(pinned(dir.join("commondir"), "../..", None)),
                read_only(guard(dir.join("config.worktree"), Kind::File)),
            ]);
        }
    }

    entries
}

/// The name `claude-attach` lists the session in `root` under: its base name, and below
/// another repository that of the outermost one before it.
///
/// A jail can create any `.git` below its own root, so what `root` itself holds does not count, and
/// neither does a repository in between.
pub(crate) fn session_name(root: &Path, home: &Path) -> OsString {
    root.ancestors()
        .skip(1)
        .take_while(|dir| *dir != home && dir.starts_with(home))
        .filter(|dir| {
            dir.join(".git")
                .symlink_metadata()
                .is_ok_and(|meta| meta.is_dir())
        })
        .last()
        .and_then(Path::file_name)
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(root.file_name().unwrap_or_default())
        .into()
}

// Symlinks are listed too, so that guard refuses them.
fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let listed: io::Result<Vec<_>> = fs::read_dir(dir).and_then(|entries| {
        entries
            .map(|entry| {
                let entry = entry?;

                Ok((entry.file_type()?, entry.path()))
            })
            .collect()
    });
    let mut dirs: Vec<PathBuf> = listed
        .unwrap_or_else(|e| fatal(&format!("cannot list {dir:?}: {e}.")))
        .into_iter()
        .filter(|(kind, _)| kind.is_dir() || kind.is_symlink())
        .map(|(_, path)| path)
        .collect();

    dirs.sort();

    dirs
}
