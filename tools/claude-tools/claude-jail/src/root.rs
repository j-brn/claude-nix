//! The session root: the repository or task directory the jail binds writable.

use std::env;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use host_service::{job, task};

use crate::config::Config;
use crate::exit::fatal;
use crate::held::hold;
use crate::jail::RUN_KEPT;
use crate::mounts::{GIT_CONFIG, Mounts, Purpose, reserved_paths};

/// The socket of the proxy that writes to GitHub, below home.
pub(crate) const GITHUB_PROXY: &str = ".local/state/claude-github/sock";

// The kernel follows no more in one path.
const MAX_LINKS: u32 = 40;

pub(crate) fn refuse_symlinked_cwd(cwd: &Path) {
    if let Some(pwd) = env::var_os("PWD").map(PathBuf::from).filter(|pwd| {
        pwd.is_absolute() && pwd != cwd && fs::canonicalize(pwd).is_ok_and(|real| real == cwd)
    }) {
        fatal(&format!(
            "the current directory is {cwd:?}, reached through a symlink as {pwd:?}; launch \
             from the real path if that is the directory you mean."
        ));
    }
}

pub(crate) fn role_checks(config: &Config, role: &str, host_exec: &str) {
    if role == "child" && host_exec == "on" {
        fatal("CLAUDE_HOST_EXEC must be off for a child session.");
    }

    if role.is_empty()
        && [task::ENV_BIND_RO, task::ENV_BIND_RW]
            .iter()
            .any(|name| env::var_os(name).is_some_and(|list| !list.is_empty()))
    {
        fatal("CLAUDE_BIND_RO and CLAUDE_BIND_RW need CLAUDE_TASK_ROLE.");
    }

    if !role.is_empty() && config.projects_dir.is_none() {
        fatal("CLAUDE_TASK_ROLE needs projectsDir in the launcher's configuration.");
    }
}

pub(crate) fn git_root(
    config: &Config,
    role: &str,
    cwd: &Path,
    home: &Path,
    task_root: Option<&Path>,
    warn: bool,
) -> (PathBuf, File) {
    let git_root = if role == "meta" {
        if task_root.is_none()
            || cwd.parent() != task_root
            || !cwd
                .file_name()
                .is_some_and(|name| task::is_name(name.as_bytes()))
        {
            fatal(&format!(
                "the meta orchestrator must start in a task directory directly below the task \
                 root, and {cwd:?} is not one."
            ));
        }

        let git = cwd.join(".git");

        if !matches!(git.symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound) {
            fatal(&format!(
                "refusing to launch the meta orchestrator from {cwd:?}, since it holds {git:?}: \
                 claude-meta creates none, and host git run there would follow its \
                 configuration; inspect and remove it, then launch again."
            ));
        }

        cwd.to_path_buf()
    } else {
        repo_root(cwd, warn)
    };
    let root = hold(&git_root)
        .filter(|file| file.metadata().is_ok_and(|meta| meta.is_dir()))
        .unwrap_or_else(|| {
            fatal(&format!(
                "the root {git_root:?} was replaced while it was checked; launch again."
            ))
        });

    refuse_root(config, Purpose::Session, role, &git_root, home, task_root);

    if role == "child" && git_root != cwd {
        fatal(&format!(
            "a child session must start in the root of its repository; the root found is \
             {git_root:?} and the current directory is {cwd:?}."
        ));
    }

    (git_root, root)
}

/// Refuses a root that would give the jail the home directory, the projects directory, other tasks,
/// the records of the jobs or a path that `reserved_paths` names, or that holds a part of the way to
/// one. A session may start in `~/.config/git` and in a directory that holds it or a part of the way.
pub(crate) fn refuse_root(
    config: &Config,
    purpose: Purpose,
    role: &str,
    git_root: &Path,
    home: &Path,
    task_root: Option<&Path>,
) {
    if holds(git_root, home) {
        fatal("refusing to launch from HOME, since this would expose everything.");
    }

    if let Some(projects_dir) = config
        .projects_dir
        .as_ref()
        .filter(|dir| holds(git_root, dir))
    {
        fatal(&format!(
            "refusing to launch from {git_root:?}, since it is or contains the projects \
             directory {projects_dir:?}."
        ));
    }

    if let Some(task_root) = task_root.filter(|task_root| {
        role != "meta" && (holds(git_root, task_root) || git_root.starts_with(task_root))
    }) {
        fatal(&format!(
            "refusing to launch from {git_root:?}, since it is, contains or lies below the task \
             root {task_root:?}."
        ));
    }

    let jobs = job_root(home);

    if jobs.starts_with(git_root) || git_root.starts_with(&jobs) {
        fatal(&format!(
            "refusing to launch from {git_root:?}, since it is, contains or lies below the job \
             root {jobs:?}."
        ));
    }

    // The meta orchestrator starts in its task directory.
    let reserved = reserved_paths(purpose)
        .filter(|path| role != "meta" || *path != task::ROOT)
        .find(|path| {
            let dir = home.join(path);

            if purpose == Purpose::Session && *path == GIT_CONFIG {
                let dir = resolved(&dir);

                git_root != dir && git_root.starts_with(dir)
            } else {
                overlaps(git_root, &dir)
            }
        });

    if let Some(path) = reserved {
        fatal(&format!(
            "refusing to launch from {git_root:?}, since it is, contains or lies below {:?}.",
            home.join(path)
        ));
    }
}

/// Whether the real path `path` is or lies below `dir`, or holds a part of the way to it.
pub(crate) fn overlaps(path: &Path, dir: &Path) -> bool {
    path.starts_with(resolved(dir)) || way_to(dir).0.iter().any(|part| part.starts_with(path))
}

/// Refuses a launch whose jail, of a session or a job, would get what only the host may use.
pub(crate) fn refuse_bound(config: &Config, home: &Path, runtime: &Path, mounts: &Mounts) {
    refuse_bound_phrase(config, home, &mounts.bind, &mounts.read_only);

    if config.github_mcp.is_some() {
        refuse_visible_proxy(home, mounts);
    }

    refuse_bound_runtime(runtime, mounts);
}

/// Refuses a launch whose jail could write to GitHub without a prompt, as when the state directory of
/// the proxy is a symlink to a place the jail sees.
fn refuse_visible_proxy(home: &Path, mounts: &Mounts) {
    let proxy = home.join(GITHUB_PROXY);
    let hidden = way_to(&proxy)
        .0
        .last()
        .is_some_and(|real| is_hidden(home, real));

    if !hidden || bound(mounts).any(|path| overlaps(&path, &proxy)) {
        fatal(&format!(
            "refusing to launch, since {proxy:?} leads to a place that the jail sees, so it could \
             reach the GitHub proxy past the filter."
        ));
    }
}

/// Refuses a launch whose jail could read or replace the phrase that tells the real unlock screen
/// from one a jail draws.
fn refuse_bound_phrase(
    config: &Config,
    home: &Path,
    bind: &[(PathBuf, PathBuf)],
    read_only: &[PathBuf],
) {
    let Some(file) = config.unlock_phrase_file.as_deref().map(Path::new) else {
        return;
    };
    let (way, unresolved) = way_to(file);

    if let Some(link) = unresolved {
        fatal(&format!(
            "refusing to launch, since the symlink {link:?} on the way to the phrase file \
             {file:?} does not resolve."
        ));
    }

    let mut bound = bind
        .iter()
        .flat_map(|(source, target)| [source.as_path(), target])
        .chain(read_only.iter().map(PathBuf::as_path))
        .chain(RUN_KEPT.map(|path| Path::new(path.trim_start_matches('-'))))
        .map(resolved);

    if let Some(dir) = bound.find(|dir| way.iter().any(|path| path.starts_with(dir))) {
        fatal(&format!(
            "refusing to launch, since the jail gets {dir:?}, which holds the phrase file \
             {file:?} or a part of the way to it."
        ));
    }

    let real = resolved(file);

    if !is_hidden(home, &real) {
        fatal(&format!(
            "refusing to launch, since the phrase file {real:?} is neither below HOME nor below \
             /run, so the jail could read it."
        ));
    }
}

/// Whether the real path `path` lies where a jail sees only what it binds. Elsewhere it sees the host's
/// files read-only, and can connect to the sockets among them.
fn is_hidden(home: &Path, path: &Path) -> bool {
    path.starts_with(resolved(home)) || path.starts_with("/run")
}

/// Refuses a launch whose jail would get more of the runtime directory than the sockets the launcher
/// adds later, since that holds the sockets of other jails, the approved pushes and the launch records.
fn refuse_bound_runtime(runtime: &Path, mounts: &Mounts) {
    let runtime = resolved(runtime);

    if let Some(path) = overlapping(&runtime, mounts) {
        fatal(&format!(
            "refusing to launch, since the jail gets {path:?}, which is, contains or lies below \
             the runtime directory {runtime:?}."
        ));
    }
}

fn overlapping(runtime: &Path, mounts: &Mounts) -> Option<PathBuf> {
    bound(mounts).find(|path| path.starts_with(runtime) || runtime.starts_with(path))
}

/// The real path of each file that the jail gets.
fn bound(mounts: &Mounts) -> impl Iterator<Item = PathBuf> {
    // A path may lead elsewhere by now, but the jail starts only with the file held for it.
    let held = mounts
        .held
        .iter()
        .filter_map(|(.., file)| fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok());

    mounts
        .bind
        .iter()
        .map(|(source, _)| source)
        .chain(&mounts.read_only)
        .map(|path| resolved(path))
        .chain(held)
}

/// The real place of each directory and symlink on the way to `file` and of the file itself, since a
/// jail that can write one could lead the way elsewhere, and the first symlink that does not resolve.
/// The way goes on through such a symlink, since a jail could create what it names.
fn way_to(file: &Path) -> (Vec<PathBuf>, Option<PathBuf>) {
    let (mut at, mut rest) = (PathBuf::from("/"), file.to_path_buf());
    let (mut way, mut links, mut unresolved) = (Vec::new(), 0, None);

    loop {
        let mut parts = rest.components();
        let Some(part) = parts.next() else {
            return (way, unresolved);
        };
        let mut after = parts.as_path().to_path_buf();

        match part {
            Component::Normal(name) => {
                at.push(name);
                way.push(at.clone());

                if let Ok(target) = fs::read_link(&at) {
                    links += 1;

                    if unresolved.is_none() && (links > MAX_LINKS || fs::metadata(&at).is_err()) {
                        unresolved = Some(at.clone());
                    }

                    if links > MAX_LINKS {
                        return (way, unresolved);
                    }

                    at.pop();
                    after = target.join(after);
                }
            }
            Component::ParentDir => {
                at.pop();
            }
            Component::RootDir => at = "/".into(),
            Component::CurDir | Component::Prefix(_) => {}
        }

        rest = after;
    }
}

/// The real path of the job root, which the first job creates.
pub(crate) fn job_root(home: &Path) -> PathBuf {
    resolved(&home.join(job::ROOT))
}

pub(crate) fn resolved(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => resolved(parent).join(name),
        _ => path.to_path_buf(),
    })
}

// Git is not run, since core.worktree in the jail-writable .git/config would choose the
// directory the next launch binds; the search stays on one filesystem, as git's does.
fn repo_root(cwd: &Path, warn: bool) -> PathBuf {
    let dev = fs::metadata(cwd).ok().map(|meta| meta.dev());

    cwd.ancestors()
        .take_while(|dir| fs::metadata(dir).is_ok_and(|meta| Some(meta.dev()) == dev))
        .find_map(|dir| match dir.join(".git").symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            git => Some((dir, git)),
        })
        .filter(|(dir, git)| {
            git.as_ref()
                .is_ok_and(|git| host_service::is_repository(dir, git))
        })
        .map_or_else(
            || {
                if warn {
                    println!("Warning: Not in a git repository; assuming current directory");
                }

                cwd.to_path_buf()
            },
            |(dir, _)| dir.to_path_buf(),
        )
}

pub(crate) fn holds(root: &Path, dir: &Path) -> bool {
    root == dir
        || fs::canonicalize(root)
            .is_ok_and(|root| fs::canonicalize(dir).is_ok_and(|dir| dir.starts_with(root)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::process;

    #[test]
    fn finds_the_runtime_directory_behind_a_link_that_was_swapped_back() {
        let dir = fs::canonicalize(env::temp_dir())
            .unwrap()
            .join(format!("claude-jail-overlap-{}", process::id()));
        let (runtime, link) = (dir.join("runtime"), dir.join("link"));
        let sockets = runtime.join("claude-ssh");

        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&sockets).unwrap();
        fs::create_dir(dir.join("harmless")).unwrap();
        symlink(dir.join("harmless"), &link).unwrap();

        let mut mounts = Mounts {
            bind: vec![],
            read_only: vec![link.clone()],
            held: vec![],
        };
        let harmless = overlapping(&runtime, &mounts);

        mounts
            .held
            .push((link, 0, 0, File::open(&sockets).unwrap()));

        let swapped = overlapping(&runtime, &mounts);

        fs::remove_dir_all(&dir).unwrap();
        assert_eq!((harmless, swapped), (None, Some(sockets)));
    }
}
