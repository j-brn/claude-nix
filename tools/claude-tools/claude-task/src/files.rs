//! The directories, files and locks the launcher and the start create, write and probe.

use std::ffi::OsString;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg, OFlag};
use nix::unistd::getuid;

pub(crate) fn user_dir(path: &Path) -> io::Result<fs::Metadata> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;

    let meta = fs::symlink_metadata(path)?;

    if !meta.is_dir() || meta.uid() != getuid().as_raw() {
        return Err(io::Error::other("not a directory of this user"));
    }

    Ok(meta)
}

pub(crate) fn private_dir(path: &Path) -> io::Result<()> {
    if user_dir(path)?.mode() & 0o7777 != 0o700 {
        return Err(io::Error::other(
            "not a directory of this user with mode 0700",
        ));
    }

    Ok(())
}

/// The directory in the user's runtime directory that holds the tasks' run directories.
pub(crate) fn run_root(runtime: &Path) -> PathBuf {
    runtime.join("claude-task")
}

/// The run directory of task `id`.
pub(crate) fn run_dir(runtime: &Path, id: &str) -> PathBuf {
    run_root(runtime).join(id)
}

pub(crate) fn env_dir(name: &str) -> Result<PathBuf, String> {
    env::var_os(name)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| format!("{name} is not set"))
}

pub(crate) fn append(path: &str, lines: &str) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(OFlag::O_NOFOLLOW.bits())
        .open(path)?;

    file.write_all(lines.as_bytes())?;
    file.sync_all()
}

pub(crate) fn replace(path: &Path, content: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();

    tmp.push(".tmp");
    replace_as(Path::new(&tmp), path, content)
}

/// Writes `content` to `tmp` and renames it to `path`, so a reader sees the old or the new text.
pub(crate) fn replace_as(tmp: &Path, path: &Path, content: &[u8]) -> io::Result<()> {
    match fs::remove_file(tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(OFlag::O_NOFOLLOW.bits())
        .open(tmp)?;

    file.write_all(content)?;
    fs::rename(tmp, path)
}

// `TMUX` and `TMUX_PANE` of the meta session, when the launcher runs in its private tmux.
pub(crate) fn meta_pane() -> Option<(OsString, OsString)> {
    let var = |name| env::var_os(name).filter(|value| !value.is_empty());

    match (var("TMUX"), var("TMUX_PANE"), var("CLAUDE_JAIL_TMUX")) {
        (Some(tmux), Some(pane), Some(marker)) if marker == "1" => Some((tmux, pane)),
        _ => None,
    }
}

/// The file in a task's run directory that names the meta session's pane, while there is one.
pub(crate) fn display_path(run: &Path) -> PathBuf {
    run.join("display")
}

pub(crate) fn write_display(run: &Path, meta: Option<&(OsString, OsString)>) -> Result<(), String> {
    let path = display_path(run);
    let Some((tmux, pane)) = meta else {
        // A file of an earlier launcher in tmux would send the children's prompts there.
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                Err(format!("{}: {e}", path.display()))
            }
            _ => Ok(()),
        };
    };
    let mut text = tmux.as_encoded_bytes().to_vec();

    text.push(b'\n');
    text.extend(pane.as_encoded_bytes());
    text.push(b'\n');

    private_dir(run)
        .and_then(|()| replace(&path, &text))
        .map_err(|e| format!("{}: {e}", path.display()))
}

pub(crate) fn lock(path: &str, task: &str) -> Result<Flock<File>, String> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(OFlag::O_NOFOLLOW.bits())
        .open(path)
        .map_err(|e| format!("{path}: {e}"))?;

    Flock::lock(file, FlockArg::LockExclusiveNonblock).map_err(|(_, e)| match e {
        Errno::EWOULDBLOCK => format!(
            "another launcher serves task {task}; claude-attach attaches to a running session"
        ),
        e => format!("{path}: {e}"),
    })
}

// Probed with a shared lock dropped at once, so the file is neither created nor waited on.
pub(crate) fn held(path: &Path) -> bool {
    host_service::open_regular(path).is_ok_and(|file| {
        matches!(
            Flock::lock(file, FlockArg::LockSharedNonblock),
            Err((_, Errno::EWOULDBLOCK))
        )
    })
}
