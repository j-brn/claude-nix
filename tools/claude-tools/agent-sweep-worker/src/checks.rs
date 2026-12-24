//! Fail-closed filesystem and git probes: an error always reads as "found" or "blocked".

use std::ffi::{CStr, CString, OsStr, OsString};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};
use std::{fs, mem};

use nix::NixPath;
use nix::errno::Errno;
use nix::fcntl::{AT_FDCWD, OFlag, OpenHow, ResolveFlag, open, openat2};
use nix::libc;
use nix::mount::{MsFlags, mount};
use nix::sched::{CloneFlags, unshare};
use nix::sys::prctl::set_dumpable;
use nix::sys::stat::{FileStat, Mode, fstat};
use nix::unistd::{chdir, getegid, geteuid, write};
use walkdir::{DirEntry, WalkDir};

pub(crate) fn is_owned(path: &Path) -> bool {
    let euid = geteuid().as_raw();

    fs::metadata(path).is_ok_and(|meta| meta.uid() == euid)
}

pub(crate) fn is_idle(path: &Path, nested: &[&Path], idle: Duration) -> bool {
    let Some(cutoff) = SystemTime::now().checked_sub(idle) else {
        return false;
    };

    !found(path, 0, nested, |entry| {
        entry.metadata().map_or(true, |meta| {
            meta.modified().map_or(true, |modified| modified > cutoff)
        })
    })
}

pub(crate) fn has_git_below(path: &Path, min_depth: usize) -> bool {
    found(path, min_depth, &[], |entry| {
        entry.file_name() == OsStr::new(".git")
    })
}

fn found(path: &Path, min_depth: usize, prune: &[&Path], hit: impl Fn(&DirEntry) -> bool) -> bool {
    WalkDir::new(path)
        .follow_root_links(false)
        .min_depth(min_depth)
        .into_iter()
        .filter_entry(|entry| !prune.iter().any(|skip| entry.path() == *skip))
        .any(|entry| entry.map_or(true, |entry| hit(&entry)))
}

pub(crate) fn is_artifact_dir(root: &Path, path: &Path, wt: &Path) -> bool {
    if path.is_symlink() || !path.is_dir() {
        return false;
    }

    prints_nothing(
        git(root, wt)
            .args(["ls-files", "--"])
            .arg(pathspec(":(literal)", path, wt)),
    )
}

pub(crate) fn can_remove(
    root: &Path,
    wt: &Path,
    repo: &Path,
    stripped: &[PathBuf],
    branches: &[String],
) -> bool {
    let mut status = git(root, wt);

    status.args(["status", "--porcelain", "--ignored", "--", "."]);

    for path in stripped {
        status.arg(pathspec(":(exclude,literal)", path, wt));
    }

    prints_nothing(&mut status) && is_merged(root, wt, repo, branches) && !has_git_below(wt, 2)
}

fn is_merged(root: &Path, wt: &Path, repo: &Path, branches: &[String]) -> bool {
    let Some(base) = branches
        .iter()
        .find(|name| succeeds(git(root, repo).args(["show-ref", "-q", "--verify", name])))
    else {
        return false;
    };

    succeeds(git(root, wt).args(["merge-base", "--is-ancestor", "HEAD", base]))
}

pub(crate) fn git(root: &Path, dir: &Path) -> Command {
    let mut git = Command::new("git");

    git.args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "--no-optional-locks",
        "-C",
    ])
    .arg(dir)
    .stdin(Stdio::null());
    confined(&mut git, root, &[]);

    git
}

/// Makes `command` run in its own user and mount namespace, where `root` is read-only apart
/// from the directories in `holes` below it.
pub(crate) fn confined(command: &mut Command, root: &Path, holes: &[&Path]) {
    let maps = [
        (c"/proc/self/setgroups", "deny".to_owned()),
        (c"/proc/self/uid_map", format!("{0} {0} 1", geteuid())),
        (c"/proc/self/gid_map", format!("{0} {0} 1", getegid())),
    ];
    // A hole outside root stays absolute, which RESOLVE_BENEATH refuses.
    let holes: Vec<CString> = holes
        .iter()
        .map(|hole| {
            let hole = hole.strip_prefix(root).unwrap_or(hole);

            CString::new(hole.as_os_str().as_bytes()).unwrap_or_default()
        })
        .collect();

    command.current_dir(root);

    // SAFETY: `enter` only makes syscalls on data built before the fork.
    unsafe {
        command.pre_exec(move || Ok(enter(&maps, &holes)?));
    }
}

// Runs between fork and exec, so it makes syscalls only. The worker is not dumpable; the child
// turns dumpable, which writing its maps needs, only once it holds no writable view of root.
fn enter(maps: &[(&CStr, String)], holes: &[CString]) -> nix::Result<()> {
    unshare(CloneFlags::CLONE_NEWUSER | CloneFlags::CLONE_NEWNS)?;
    mount(
        None::<&CStr>,
        c"/",
        None::<&CStr>,
        MsFlags::MS_REC | MsFlags::MS_PRIVATE,
        None::<&CStr>,
    )?;

    // unshare moved the cwd, root, into the new mount namespace; an fd opened before would not be.
    let top = clone_tree(AT_FDCWD)?;

    set_read_only(&top, true)?;
    move_mount(&top, AT_FDCWD)?;
    chdir(c"/")?;
    set_dumpable(true)?;

    for (path, map) in maps {
        write(
            open(*path, OFlag::O_WRONLY | OFlag::O_CLOEXEC, Mode::empty())?,
            map.as_bytes(),
        )?;
    }

    for hole in holes {
        // O_PATH|O_NOFOLLOW opens a symlink itself, so only fstat proves a directory.
        let target = open_beneath(&top, hole.as_c_str(), OFlag::O_PATH)?;

        if !is_dir(&fstat(&target)?) {
            return Err(Errno::ENOTDIR);
        }

        let tree = clone_tree(target.as_fd())?;

        set_read_only(&tree, false)?;
        move_mount(&tree, target.as_fd())?;
    }

    // The nix crate opens its fds without O_CLOEXEC.
    // SAFETY: close_range takes no pointers.
    Errno::result(unsafe {
        libc::close_range(
            3,
            libc::c_uint::MAX,
            libc::CLOSE_RANGE_CLOEXEC as libc::c_int,
        )
    })?;

    Ok(())
}

fn clone_tree(dir: BorrowedFd) -> nix::Result<OwnedFd> {
    let flags = libc::OPEN_TREE_CLONE
        | libc::OPEN_TREE_CLOEXEC
        | (libc::AT_EMPTY_PATH | libc::AT_RECURSIVE) as libc::c_uint;

    // SAFETY: the path is a C string literal, and on success the new fd is ours alone.
    unsafe {
        let fd = Errno::result(libc::syscall(
            libc::SYS_open_tree,
            dir.as_raw_fd(),
            c"".as_ptr(),
            flags,
        ))?;

        Ok(OwnedFd::from_raw_fd(fd as RawFd))
    }
}

fn set_read_only(tree: &OwnedFd, read_only: bool) -> nix::Result<()> {
    let (attr_set, attr_clr) = if read_only {
        (libc::MOUNT_ATTR_RDONLY, 0)
    } else {
        (0, libc::MOUNT_ATTR_RDONLY)
    };
    let attr = libc::mount_attr {
        attr_set,
        attr_clr,
        propagation: 0,
        userns_fd: 0,
    };

    // SAFETY: the path is a C string literal, and `attr` outlives the call that gets its size.
    Errno::result(unsafe {
        libc::syscall(
            libc::SYS_mount_setattr,
            tree.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_RECURSIVE,
            &raw const attr,
            mem::size_of_val(&attr),
        )
    })
    .map(drop)
}

fn move_mount(tree: &OwnedFd, onto: BorrowedFd) -> nix::Result<()> {
    // SAFETY: both paths are C string literals.
    Errno::result(unsafe {
        libc::syscall(
            libc::SYS_move_mount,
            tree.as_raw_fd(),
            c"".as_ptr(),
            onto.as_raw_fd(),
            c"".as_ptr(),
            libc::MOVE_MOUNT_F_EMPTY_PATH | libc::MOVE_MOUNT_T_EMPTY_PATH,
        )
    })
    .map(drop)
}

/// Opens `path` below `dir` without following a symlink or crossing a mount.
pub(crate) fn open_beneath<P: ?Sized + NixPath>(
    dir: impl AsFd,
    path: &P,
    flags: OFlag,
) -> nix::Result<OwnedFd> {
    let how = OpenHow::new()
        .flags(flags | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC)
        .resolve(
            ResolveFlag::RESOLVE_BENEATH
                | ResolveFlag::RESOLVE_NO_SYMLINKS
                | ResolveFlag::RESOLVE_NO_XDEV,
        );

    openat2(dir, path, how)
}

pub(crate) fn succeeds(command: &mut Command) -> bool {
    command.status().is_ok_and(|status| status.success())
}

fn prints_nothing(command: &mut Command) -> bool {
    command
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|output| output.status.success() && output.stdout.is_empty())
}

fn pathspec(magic: &str, path: &Path, wt: &Path) -> OsString {
    let mut spec = OsString::from(magic);

    spec.push(path.strip_prefix(wt).unwrap_or(path));

    spec
}

pub(crate) fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

pub(crate) fn is_dir(stat: &FileStat) -> bool {
    stat.st_mode & libc::S_IFMT == libc::S_IFDIR
}

pub(crate) fn is_below(path: &Path, dir: &Path) -> bool {
    path != dir && path.starts_with(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::process;

    #[test]
    fn unreadable_directory_counts_as_git_below() {
        let dir = std::env::temp_dir().join(format!("agent-sweep-unit-{}", process::id()));
        let locked = dir.join("locked");

        fs::create_dir_all(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

        let git_below = has_git_below(&dir, 0);

        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(git_below);
    }
}
