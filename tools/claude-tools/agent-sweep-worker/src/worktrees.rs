//! The git worktrees under ROOT and the artifact directories found in them.

use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use nix::fcntl::OFlag;
use walkdir::{DirEntry, WalkDir};

use crate::checks::{git, is_below, open_beneath};
use crate::tree::open_root;

const NOT_SEARCHED: [&str; 4] = ["target", "node_modules", ".direnv", ".claude"];

pub(crate) struct Worktree {
    pub(crate) repo: PathBuf,
    pub(crate) path: PathBuf,
    pub(crate) real: PathBuf,
    pub(crate) locked: bool,
    pub(crate) admin: Option<PathBuf>,
}

pub(crate) fn collect_worktrees(root: &Path) -> Vec<Worktree> {
    let mut worktrees = Vec::new();
    let Ok(root_real) = fs::canonicalize(root) else {
        return worktrees;
    };

    for repo in find_repos(root) {
        let Ok(repo_real) = fs::canonicalize(&repo) else {
            continue;
        };
        let Ok(list) = git(root, &repo)
            .args(["worktree", "list", "--porcelain", "-z"])
            .stderr(Stdio::null())
            .output()
        else {
            continue;
        };
        let mut path: Option<&[u8]> = None;
        let mut locked = false;

        for line in list.stdout.split(|&byte| byte == 0) {
            if let Some(recorded) = line.strip_prefix(b"worktree ") {
                path = Some(recorded);
            } else if line.starts_with(b"locked") {
                locked = true;
            } else if line.is_empty() {
                if let Some(recorded) = path.take() {
                    let recorded = Path::new(OsStr::from_bytes(recorded));

                    // The service sees only ROOT, so anything outside it looks
                    // missing even while it is in use.
                    if let Ok(real) = fs::canonicalize(recorded)
                        && is_below(recorded, root)
                        && is_below(&real, &root_real)
                    {
                        let admin = admin_dir(root, &repo, recorded);

                        if real == repo_real || admin.is_some() {
                            worktrees.push(Worktree {
                                repo: repo.clone(),
                                path: recorded.to_path_buf(),
                                real,
                                locked,
                                admin,
                            });
                        }
                    }
                }

                locked = false;
            }
        }
    }

    worktrees
}

fn find_repos(path: &Path) -> Vec<PathBuf> {
    WalkDir::new(path)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|entry| {
            entry.file_type().is_dir()
                && !NOT_SEARCHED.iter().any(|skip| entry.file_name() == *skip)
        })
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name() == ".git")
        .filter_map(|entry| entry.path().parent().map(Path::to_path_buf))
        .collect()
}

pub(crate) fn nested<'a>(path: &Path, worktrees: &'a [Worktree]) -> Vec<&'a Path> {
    let Ok(real) = fs::canonicalize(path) else {
        return Vec::new();
    };

    worktrees
        .iter()
        .map(|worktree| worktree.real.as_path())
        .filter(|other| is_below(other, &real))
        .collect()
}

pub(crate) fn profile_dirs(target: &Path) -> Vec<PathBuf> {
    WalkDir::new(target)
        .min_depth(1)
        .max_depth(2)
        .into_iter()
        .filter_entry(|entry| entry.file_type().is_dir())
        .filter_map(Result::ok)
        .map(DirEntry::into_path)
        .filter(|dir| dir.join(".fingerprint").exists())
        .collect()
}

pub(crate) fn node_modules(dir: &Path) -> Vec<PathBuf> {
    WalkDir::new(dir)
        .min_depth(1)
        .into_iter()
        .filter_entry(|entry| entry.file_type().is_dir() && !entry.path().join(".git").exists())
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name() == "node_modules")
        .map(DirEntry::into_path)
        .collect()
}

// A linked worktree counts only when its `.git` file and its admin directory's `gitdir` name
// each other, so a forged `gitdir` cannot pass off another checkout as a worktree.
fn admin_dir(root: &Path, repo: &Path, wt: &Path) -> Option<PathBuf> {
    let link = read_beneath(root, &wt.join(".git"))?;
    let admin = Path::new(OsStr::from_bytes(line(&link).strip_prefix(b"gitdir: ")?));

    if admin.parent() != Some(repo.join(".git/worktrees").as_path()) || admin.file_name().is_none()
    {
        return None;
    }

    let back = read_beneath(root, &admin.join("gitdir"))?;

    (line(&back) == wt.join(".git").as_os_str().as_bytes()).then(|| admin.to_path_buf())
}

fn line(content: &[u8]) -> &[u8] {
    content.strip_suffix(b"\n").unwrap_or(content)
}

fn read_beneath(root: &Path, path: &Path) -> Option<Vec<u8>> {
    let root_fd = open_root(root).ok()?;
    let rel = path.strip_prefix(root).ok()?;
    // O_NONBLOCK keeps a planted FIFO from stalling the sweep.
    let file = open_beneath(&root_fd, rel, OFlag::O_RDONLY | OFlag::O_NONBLOCK).ok()?;
    let mut content = Vec::new();

    fs::File::from(file)
        .take(4096)
        .read_to_end(&mut content)
        .ok()?;

    Some(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::tests::scratch;

    #[test]
    fn admin_dir_needs_a_mutual_pair_below_the_repo() {
        let dir = scratch("admin-dir");
        let root = dir.join("root");
        let repo = root.join("repo");
        let wt = root.join("wt");
        let admin = repo.join(".git/worktrees/wt");
        let link = |target: &Path| {
            fs::write(wt.join(".git"), format!("gitdir: {}\n", target.display())).unwrap();
        };
        let back = |admin: &Path, target: &Path| {
            fs::create_dir_all(admin).unwrap();
            fs::write(admin.join("gitdir"), format!("{}\n", target.display())).unwrap();
        };

        fs::create_dir_all(&wt).unwrap();
        link(&admin);
        back(&admin, &wt.join(".git"));
        assert_eq!(admin_dir(&root, &repo, &wt), Some(admin.clone()));

        back(&admin, &root.join("other/.git"));
        assert_eq!(admin_dir(&root, &repo, &wt), None, "forged back-pointer");

        let elsewhere = root.join("elsewhere/wt");

        link(&elsewhere);
        back(&elsewhere, &wt.join(".git"));
        assert_eq!(admin_dir(&root, &repo, &wt), None, "outside .git/worktrees");

        link(&repo.join(".git/worktrees/.."));
        back(&repo.join(".git"), &wt.join(".git"));
        assert_eq!(admin_dir(&root, &repo, &wt), None, "admin name ..");
        fs::remove_dir_all(&dir).unwrap();
    }
}
