//! The binds and variables a claude-task session gets from its environment.

use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::{env, fs};

use host_service::{printable, task};

use crate::exit::fatal;
use crate::held::hold;
use crate::root::holds;

/// The entries the task's environment lists, and the two directories they are checked against.
pub(crate) struct TaskBinds {
    pub(crate) task_root: Option<PathBuf>,
    pub(crate) projects: Option<PathBuf>,
    pub(crate) read_only: Vec<(PathBuf, File)>,
    pub(crate) writable: Vec<(PathBuf, File)>,
}

impl TaskBinds {
    pub(crate) fn from_env(
        role: &str,
        home: &Path,
        task_root: Option<PathBuf>,
        projects_dir: Option<&Path>,
    ) -> Self {
        let projects = projects_dir.and_then(|dir| fs::canonicalize(dir).ok());
        let mut read_only = bind_list(
            task::ENV_BIND_RO,
            false,
            task_root.as_deref(),
            projects.as_deref(),
        );
        let writable = bind_list(
            task::ENV_BIND_RW,
            true,
            task_root.as_deref(),
            projects.as_deref(),
        );

        read_only.extend(task_projects(
            role,
            home,
            task_root.as_deref(),
            projects.as_deref(),
        ));

        Self {
            task_root,
            projects,
            read_only,
            writable,
        }
    }

    /// The id of the session's task: the directory the meta orchestrator starts in, or the task
    /// directory a child session binds.
    pub(crate) fn task_id(&self, role: &str, git_root: &Path) -> Option<OsString> {
        match role {
            "meta" => git_root.file_name().map(OsString::from),
            "child" => {
                let tasks: Vec<&[u8]> = self
                    .read_only
                    .iter()
                    .filter_map(|(path, _)| {
                        match below_task_root(path, self.task_root.as_deref())[..] {
                            [id] if is_task(id, b"") => Some(id),
                            _ => None,
                        }
                    })
                    .collect();
                let [id] = tasks[..] else {
                    fatal(
                        "CLAUDE_BIND_RO must list exactly one task directory for a child session.",
                    );
                };

                Some(OsStr::from_bytes(id).into())
            }
            _ => None,
        }
    }
}

fn below(path: &Path, dir: Option<&Path>) -> bool {
    dir.is_some_and(|dir| path != dir && path.starts_with(dir))
}

fn is_task(name: &[u8], suffix: &[u8]) -> bool {
    name.strip_suffix(suffix).is_some_and(task::is_name)
}

fn below_task_root<'a>(path: &'a Path, task_root: Option<&Path>) -> Vec<&'a [u8]> {
    task_root
        .and_then(|root| path.strip_prefix(root).ok())
        .map_or_else(Vec::new, |rest| {
            rest.iter().map(OsStrExt::as_bytes).collect()
        })
}

fn bind_list(
    name: &str,
    writable: bool,
    task_root: Option<&Path>,
    projects: Option<&Path>,
) -> Vec<(PathBuf, File)> {
    let list = env::var_os(name).filter(|list| !list.is_empty());

    list.iter()
        .flat_map(env::split_paths)
        .map(|entry| {
            let Some((entry, file)) = fs::canonicalize(&entry)
                .ok()
                .filter(|path| *path == entry)
                .and_then(|path| hold(&path).map(|file| (path, file)))
            else {
                fatal(&format!(
                    "{name} entry {entry:?} is not a canonical path: it is relative, missing, \
                     or reached through a symlink or \"..\"."
                ));
            };
            let meta = file.metadata().ok();
            let is_dir = meta.as_ref().is_some_and(Metadata::is_dir);
            let is_socket = meta.is_some_and(|meta| meta.file_type().is_socket());
            let task_parts = below_task_root(&entry, task_root);

            if writable {
                if !is_dir && !is_socket {
                    fatal(&format!(
                        "{name} entry {entry:?} is not a directory or a socket."
                    ));
                }

                let fits = match task_parts[..] {
                    [part] => is_socket && is_task(part, b".sock"),
                    [part, _] => is_dir && is_task(part, b".out"),
                    _ => false,
                };

                if !fits {
                    fatal(&format!(
                        "{name} entry {entry:?} is not a task socket or a child's out directory."
                    ));
                }
            } else {
                if !is_dir {
                    fatal(&format!("{name} entry {entry:?} is not a directory."));
                }

                if !matches!(task_parts[..], [part] if is_task(part, b"") || is_task(part, b".out"))
                    && !(below(&entry, projects)
                        && entry
                            .join(".git")
                            .symlink_metadata()
                            .is_ok_and(|git| host_service::is_repository(&entry, &git)))
                {
                    fatal(&format!(
                        "{name} entry {entry:?} is neither a repository below the projects \
                         directory nor a task or out directory directly below the task root."
                    ));
                }
            }

            (entry, file)
        })
        .collect()
}

fn task_projects(
    role: &str,
    home: &Path,
    task_root: Option<&Path>,
    projects: Option<&Path>,
) -> Option<(PathBuf, File)> {
    let value = env::var_os(task::ENV_PROJECTS).filter(|value| !value.is_empty())?;

    if role != "meta" {
        fatal("CLAUDE_TASK_PROJECTS needs CLAUDE_TASK_ROLE=meta.");
    }

    let Some(dir) = projects.filter(|dir| dir.as_os_str() == value) else {
        fatal(&format!(
            "CLAUDE_TASK_PROJECTS must be the canonical projects directory, and {value:?} is \
             not."
        ));
    };

    if holds(dir, home) {
        fatal(&format!(
            "refusing to bind the projects directory {dir:?}, since it is or contains HOME \
             {home:?}."
        ));
    }

    if let Some(task_root) =
        task_root.filter(|task_root| holds(dir, task_root) || dir.starts_with(task_root))
    {
        fatal(&format!(
            "refusing to bind the projects directory {dir:?}, since it is, contains or lies \
             below the task root {task_root:?}."
        ));
    }

    let Some(file) = hold(dir) else {
        fatal(&format!(
            "the projects directory {dir:?} was replaced while it was checked; launch again."
        ));
    };

    if !file.metadata().is_ok_and(|meta| meta.is_dir()) {
        fatal(&format!("CLAUDE_TASK_PROJECTS {dir:?} is not a directory."));
    }

    Some((dir.to_path_buf(), file))
}

// The task's child sessions write below the meta orchestrator's read-only binds, and its broker's
// prompt lists each of them in its first sentence, joined by commas.
pub(crate) fn meta_roots(
    role: &str,
    host_exec: &str,
    entries: &[(PathBuf, File)],
) -> Option<Vec<PathBuf>> {
    if role != "meta" || host_exec != "on" {
        return None;
    }

    let roots: Vec<PathBuf> = entries.iter().map(|(path, _)| path.clone()).collect();

    if let Some(path) = roots.iter().find(|path| {
        let shown = path.as_os_str().as_bytes();

        !printable(shown) || shown.contains(&b',')
    }) {
        fatal(&format!(
            "refusing to launch the meta orchestrator: {path:?} would be listed in host prompts \
             and holds a character other than printable ASCII, or a comma."
        ));
    }

    Some(roots)
}

pub(crate) fn task_env(role: &str) -> Vec<(&'static str, OsString)> {
    task::ENV
        .into_iter()
        .filter(|_| !role.is_empty())
        .filter_map(|name| Some((name, env::var_os(name).filter(|value| !value.is_empty())?)))
        .collect()
}
