//! The task's repositories, task root and task id, resolved and checked before use.

use std::path::{Path, PathBuf};
use std::{fs, io};

use host_service::{json_string, printable, task};

use crate::request::{repo_path, slug};

#[derive(Clone)]
pub(crate) struct Repo {
    pub(crate) path: String,
    pub(crate) slug: String,
}

pub(crate) fn canonical(path: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))
}

pub(crate) fn resolve_task(root: &Path, task: &str) -> Result<String, String> {
    task::resolve(root, task).map_err(|e| format!("task {}: {e}", json_string(task)))
}

pub(crate) fn task_root(path: &Path) -> Result<String, String> {
    Ok(canonical(path)?
        .to_str()
        .filter(|root| printable(root.as_bytes()) && !root.contains(':'))
        .ok_or("the task root must be printable ASCII without ':'")?
        .to_owned())
}

pub(crate) enum Clash<'a> {
    Invalid,
    Slug(&'a Repo),
    Nested(&'a Repo),
}

pub(crate) fn candidate<'a>(repos: &'a [Repo], path: &str) -> Result<Repo, Clash<'a>> {
    let slug = slug(path)
        .filter(|_| repo_path(path))
        .ok_or(Clash::Invalid)?;

    if let Some(other) = repos.iter().find(|repo| repo.slug == slug) {
        return Err(Clash::Slug(other));
    }

    // A child's writable repository would otherwise lie inside a sibling's read-only bind.
    if let Some(outer) = repos.iter().find(|repo| {
        Path::new(path).starts_with(&repo.path) || Path::new(&repo.path).starts_with(path)
    }) {
        return Err(Clash::Nested(outer));
    }

    Ok(Repo {
        path: path.into(),
        slug,
    })
}

pub(crate) fn repositories(paths: Vec<String>) -> Result<Vec<Repo>, String> {
    let mut repos: Vec<Repo> = Vec::new();

    for path in paths {
        let repo = candidate(&repos, &path).map_err(|clash| match clash {
            Clash::Invalid => format!("invalid repository {}", json_string(&path)),
            Clash::Slug(other) => format!("two repositories share the slug {}", other.slug),
            Clash::Nested(outer) => format!(
                "the repositories {} and {} are nested",
                json_string(&outer.path),
                json_string(&path)
            ),
        })?;

        repos.push(repo);
    }

    Ok(repos)
}

pub(crate) fn recorded_members(path: &str) -> Result<Vec<Repo>, String> {
    let text = match fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        text => text.map_err(|e| format!("{path}: {e}"))?,
    };

    let mut lines: Vec<String> = Vec::new();

    // Removing a member by hand can leave a blank line, and a retried record can repeat one.
    for line in text.lines().filter(|line| !line.is_empty()) {
        if !lines.iter().any(|seen| seen == line) {
            lines.push(line.into());
        }
    }

    repositories(lines).map_err(|e| format!("{path}: {e}"))
}

pub(crate) fn check_repo(projects: &Path, repo: &Repo) -> Result<(), &'static str> {
    let path = Path::new(&repo.path);

    // Tested before the filesystem is touched, so a path outside cannot probe for existence.
    if !path
        .strip_prefix(projects)
        .is_ok_and(|rest| !rest.as_os_str().is_empty())
    {
        return Err("outside the projects directory");
    }

    // A jail binds directories inside `.git` onto themselves and can make them look like a repository.
    if path.iter().any(|part| part == ".git") {
        return Err("not a git repository");
    }

    if !fs::canonicalize(path).is_ok_and(|real| real.as_os_str() == path.as_os_str()) {
        return Err("not canonical");
    }

    if !fs::symlink_metadata(path.join(".git"))
        .is_ok_and(|git| host_service::is_repository(path, &git))
    {
        return Err("not a git repository");
    }

    Ok(())
}
