//! The session root: the repository or task directory the jail binds writable.

use std::env;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use host_service::{job, task};

use crate::config::Config;
use crate::exit::fatal;
use crate::held::hold;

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

    refuse_root(config, role, &git_root, home, task_root);

    if role == "child" && git_root != cwd {
        fatal(&format!(
            "a child session must start in the root of its repository; the root found is \
             {git_root:?} and the current directory is {cwd:?}."
        ));
    }

    (git_root, root)
}

/// Refuses a root that would give the jail the home directory, the projects directory, other tasks
/// or the records of the jobs.
pub(crate) fn refuse_root(
    config: &Config,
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
