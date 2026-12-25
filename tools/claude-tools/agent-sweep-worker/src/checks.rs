//! Filesystem and git probes, and the limits on the child processes that run them. A filesystem
//! probe that cannot tell answers "found" or "in use"; a git probe that cannot run is an error.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime};
use std::{env, fs, io, mem, thread};

use host_service::job;
use nix::NixPath;
use nix::errno::Errno;
use nix::fcntl::{AT_FDCWD, FcntlArg, OFlag, OpenHow, ResolveFlag, fcntl, open, openat2};
use nix::libc;
use nix::mount::{MsFlags, mount};
use nix::sched::{CloneFlags, unshare};
use nix::sys::prctl::set_dumpable;
use nix::sys::resource::{Resource, setrlimit};
use nix::sys::signal::{Signal, killpg};
use nix::sys::stat::{FileStat, Mode, fstat};
use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid};
use nix::unistd::{Pid, chdir, getegid, geteuid, write};
use walkdir::{DirEntry, WalkDir};

const GIT_TIME_LIMIT: Duration = Duration::from_secs(30);
const CHILD_POLL_INTERVAL: Duration = Duration::from_millis(2);
const MAX_CHILD_DATA_BYTES: u64 = 1 << 30;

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

/// Whether `path` is a real directory of the worktree `wt` without files that git tracks.
pub(crate) fn is_artifact_dir(root: &Path, path: &Path, wt: &Path) -> io::Result<bool> {
    if !is_real_dir(path) {
        return Ok(false);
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
) -> io::Result<bool> {
    let mut status = git(root, wt);

    status.args(["status", "--porcelain", "--ignored", "--", "."]);

    for path in stripped {
        status.arg(pathspec(":(exclude,literal)", path, wt));
    }

    Ok(prints_nothing(&mut status)?
        && is_merged(root, wt, repo, branches)?
        && !has_git_below(wt, 2))
}

fn is_merged(root: &Path, wt: &Path, repo: &Path, branches: &[String]) -> io::Result<bool> {
    for name in branches {
        if prints_nothing(git(root, repo).args(["show-ref", "-q", "--verify", name]))? {
            return prints_nothing(git(root, wt).args([
                "merge-base",
                "--is-ancestor",
                "HEAD",
                name,
            ]));
        }
    }

    Ok(false)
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
    .env("GIT_NO_LAZY_FETCH", "1")
    .stdin(Stdio::null());
    confined(&mut git, root, &[]);

    git
}

/// Makes `command` run with a memory limit in its own user and mount namespace, where `root` is
/// read-only apart from the directories in `holes` below it, and the records of jobs and sessions
/// are hidden.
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

    let records = [("HOME", job::ROOT), ("XDG_RUNTIME_DIR", job::SESSIONS)].map(|(name, dir)| {
        let base = env::var_os(name).expect("main checked that it is an absolute path");

        CString::new(Path::new(&base).join(dir).into_os_string().into_vec())
            .expect("an environment variable holds no NUL")
    });

    command.current_dir(root);

    // SAFETY: `enter` only makes syscalls on data built before the fork.
    unsafe {
        command.pre_exec(move || Ok(enter(&maps, &records, &holes)?));
    }
}

// Runs between fork and exec, so it makes syscalls only. The worker is not dumpable; the child
// turns dumpable, which writing its maps needs, only once it holds no writable view of root.
fn enter(maps: &[(&CStr, String)], records: &[CString], holes: &[CString]) -> nix::Result<()> {
    setrlimit(
        Resource::RLIMIT_DATA,
        MAX_CHILD_DATA_BYTES,
        MAX_CHILD_DATA_BYTES,
    )?;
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

    for dir in records {
        hide(dir)?;
    }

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

fn hide(dir: &CStr) -> nix::Result<()> {
    let flags = MsFlags::MS_RDONLY | MsFlags::MS_NOSUID | MsFlags::MS_NODEV | MsFlags::MS_NOEXEC;

    match mount(None::<&CStr>, dir, Some(c"tmpfs"), flags, None::<&CStr>) {
        Err(Errno::ENOENT) => Ok(()),
        mounted => mounted,
    }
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

/// Opens `path`, which must be below `root`, as `open_beneath` does.
pub(crate) fn open_below_root(root: &Path, path: &Path, flags: OFlag) -> nix::Result<OwnedFd> {
    let rel = path.strip_prefix(root).map_err(|_| Errno::EXDEV)?;

    open_beneath(open_root(root)?, rel, flags)
}

pub(crate) fn open_root(root: &Path) -> nix::Result<OwnedFd> {
    open(
        root,
        OFlag::O_PATH | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
}

/// Reads at most `limit` bytes of the file at `path` below `root`.
pub(crate) fn read_beneath(root: &Path, path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    // O_NONBLOCK keeps a planted FIFO from stalling the sweep.
    let file = open_below_root(root, path, OFlag::O_RDONLY | OFlag::O_NONBLOCK)?;
    let mut content = Vec::new();

    File::from(file).take(limit).read_to_end(&mut content)?;

    Ok(content)
}

/// Runs `command` until it ends or has printed more than `max_output` bytes to a piped stdout,
/// then kills what is left of its process group. Running for longer than `time_limit` is an error.
pub(crate) fn run(
    command: &mut Command,
    time_limit: Duration,
    max_output: usize,
) -> io::Result<Output> {
    let mut child = command.process_group(0).spawn()?;
    let stdout = read_until_end(&mut child, time_limit, max_output);
    // The child is not reaped yet, so this group still exists, and killing it cannot fail.
    let _ = killpg(pid(&child), Signal::SIGKILL);
    let status = child.wait()?;

    Ok(Output {
        status,
        stdout: stdout?,
        stderr: Vec::new(),
    })
}

fn read_until_end(
    child: &mut Child,
    time_limit: Duration,
    max_output: usize,
) -> io::Result<Vec<u8>> {
    let started = Instant::now();
    let flags = WaitPidFlag::WEXITED | WaitPidFlag::WNOHANG | WaitPidFlag::WNOWAIT;
    let mut stdout = child.stdout.take();
    let mut printed = Vec::new();

    // Not a blocking read, because a process that left the group can keep the pipe open.
    if let Some(pipe) = &stdout {
        fcntl(pipe, FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;
    }

    loop {
        let has_ended = waitid(Id::Pid(pid(child)), flags)? != WaitStatus::StillAlive;

        if let Some(pipe) = &mut stdout {
            let left = max_output + 1 - printed.len();

            match pipe.take(left as u64).read_to_end(&mut printed) {
                Err(err) if err.kind() != io::ErrorKind::WouldBlock => return Err(err),
                _ => {}
            }
        }

        if has_ended || printed.len() > max_output {
            return Ok(printed);
        }

        if started.elapsed() > time_limit {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("a child process ran for over {} s", time_limit.as_secs()),
            ));
        }

        thread::sleep(CHILD_POLL_INTERVAL);
    }
}

fn pid(child: &Child) -> Pid {
    Pid::from_raw(child.id().cast_signed())
}

/// Runs a command from `git` and returns its output, of which more than `max_output` bytes are an
/// error.
pub(crate) fn run_git(git: &mut Command, max_output: usize) -> io::Result<Output> {
    let output = run(
        git.stdout(Stdio::piped()).stderr(Stdio::null()),
        GIT_TIME_LIMIT,
        max_output,
    )?;

    if output.stdout.len() > max_output {
        return Err(io::Error::other("git printed too much"));
    }

    Ok(output)
}

fn prints_nothing(git: &mut Command) -> io::Result<bool> {
    let output = run(
        git.stdout(Stdio::piped()).stderr(Stdio::null()),
        GIT_TIME_LIMIT,
        0,
    )?;

    Ok(output.status.success() && output.stdout.is_empty())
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
