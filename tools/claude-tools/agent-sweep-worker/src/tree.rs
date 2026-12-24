//! Removes or measures a directory tree below ROOT, and formats the size.

use std::ffi::CString;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};

use nix::NixPath;
use nix::dir::Dir;
use nix::errno::Errno;
use nix::fcntl::{AtFlags, OFlag};
use nix::sys::stat::{FileStat, fstat, fstatat};
use nix::unistd::{UnlinkatFlags, unlinkat};

use crate::checks::{is_dir, open_beneath, open_root};

// Nothing is followed out of root, through a symlink or onto another file system.
pub(crate) fn remove_tree(root: &Path, path: &Path) -> nix::Result<u64> {
    walk_tree(root, path, true)
}

/// Removes `path`, and before the rest of it the paths in `first` that exist.
pub(crate) fn remove_in_order(root: &Path, path: &Path, first: &[PathBuf]) -> nix::Result<u64> {
    let mut size = 0;

    for path in first {
        size += match remove_tree(root, path) {
            Err(Errno::ENOENT) => 0,
            removed => removed?,
        };
    }

    Ok(size + remove_tree(root, path)?)
}

pub(crate) fn measure(root: &Path, path: &Path) -> nix::Result<u64> {
    walk_tree(root, path, false)
}

fn walk_tree(root: &Path, path: &Path, delete: bool) -> nix::Result<u64> {
    let rel = path.strip_prefix(root).map_err(|_| Errno::EXDEV)?;
    let name = rel.file_name().ok_or(Errno::EINVAL)?;
    let parent = match rel.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let parent = open_beneath(open_root(root)?, parent, OFlag::O_PATH | OFlag::O_DIRECTORY)?;

    walk_at(parent.as_fd(), name, fstat(&parent)?.st_dev, delete)
}

fn walk_at<P: ?Sized + NixPath>(
    dir: BorrowedFd,
    name: &P,
    dev: u64,
    delete: bool,
) -> nix::Result<u64> {
    let stat = fstatat(dir, name, AtFlags::AT_SYMLINK_NOFOLLOW)?;

    if stat.st_dev != dev {
        return Err(Errno::EXDEV);
    }

    let mut size = bytes(&stat);

    if is_dir(&stat) {
        let mut sub = Dir::from_fd(open_beneath(
            dir,
            name,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY,
        )?)?;
        let names: Vec<CString> = sub
            .iter()
            .map(|entry| entry.map(|entry| entry.file_name().to_owned()))
            .collect::<nix::Result<_>>()?;

        for name in names
            .iter()
            .filter(|name| ![c".", c".."].contains(&name.as_c_str()))
        {
            size += walk_at(sub.as_fd(), name.as_c_str(), dev, delete)?;
        }
    }

    if delete {
        unlinkat(dir, name, unlink_flag(&stat))?;
    }

    Ok(size)
}

fn unlink_flag(stat: &FileStat) -> UnlinkatFlags {
    if is_dir(stat) {
        UnlinkatFlags::RemoveDir
    } else {
        UnlinkatFlags::NoRemoveDir
    }
}

fn bytes(stat: &FileStat) -> u64 {
    u64::try_from(stat.st_blocks).unwrap_or(0) * 512
}

pub(crate) fn human(bytes: u64) -> String {
    let units = ["B", "K", "M", "G", "T"];
    let mut size = bytes as f64;
    let mut unit = 0;

    while size >= 1024.0 && unit < units.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }

    format!("{size:.1}{}", units[unit])
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::unix::fs::symlink;
    use std::{fs, process};

    use super::*;

    pub(crate) fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("agent-sweep-{name}-{}", process::id()));

        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("root")).unwrap();

        dir
    }

    #[test]
    fn symlink_inside_the_tree_is_unlinked_not_followed() {
        let dir = scratch("symlink-inside");
        let root = dir.join("root");
        let tree = root.join("tree");
        let victim = dir.join("victim");

        fs::create_dir_all(tree.join("sub")).unwrap();
        fs::create_dir_all(&victim).unwrap();
        fs::write(victim.join("keep"), "x\n").unwrap();
        fs::write(tree.join("sub/file"), "x\n").unwrap();
        symlink(&victim, tree.join("sub/link")).unwrap();

        let measured = measure(&root, &tree);

        assert!(tree.join("sub/link").is_symlink(), "measuring deleted");

        let removed = remove_tree(&root, &tree);

        assert!(!tree.exists(), "tree not removed: {removed:?}");
        assert!(victim.join("keep").exists(), "symlink target was deleted");
        assert!(measured.unwrap() > 0 && measured == removed);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn symlinked_parent_is_refused() {
        let dir = scratch("symlinked-parent");
        let root = dir.join("root");
        let real = root.join("real");

        fs::create_dir_all(real.join("tree")).unwrap();
        fs::write(real.join("tree/file"), "x\n").unwrap();
        symlink("real", root.join("link")).unwrap();

        assert!(remove_tree(&root, &root.join("link/tree/file")).is_err());
        assert!(remove_tree(&root, &root.join("link/tree")).is_err());
        assert!(
            real.join("tree/file").exists(),
            "followed a symlinked parent"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
