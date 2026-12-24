//! Paths the launcher holds open from its check on, so the jail's first command can confirm that
//! each mount shows the same file.

use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use nix::fcntl::OFlag;
use nix::unistd::geteuid;

use crate::exit::fatal;

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    File,
    Dir,
}

#[derive(Clone, Copy)]
pub(crate) enum Access {
    ReadOnly,
    Writable,
}

pub(crate) fn open_path(path: &Path) -> Option<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags((OFlag::O_PATH | OFlag::O_NOFOLLOW).bits())
        .open(path)
        .ok()
}

pub(crate) fn hold(path: &Path) -> Option<File> {
    host_service::open_held(path)
        .ok()
        .filter(|(_, real)| real == path)
        .map(|(file, _)| file)
}

// The entry is created below its held parent so a swapped path component cannot move the creation;
// a parent that is itself a symlink is held as the link, and the kernel refuses a creation below it.
pub(crate) fn create(path: &Path, kind: Kind) -> Option<File> {
    let parent = hold(path.parent()?)?;
    let path = Path::new(&format!("/proc/self/fd/{}", parent.as_raw_fd())).join(path.file_name()?);

    match kind {
        Kind::Dir => {
            let _ = fs::create_dir(&path);
            None
        }
        Kind::File => OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(OFlag::O_NOFOLLOW.bits())
            .open(&path)
            .ok(),
    }
}

// The jail can write the entry's parent, so it could leave a symlink there, or a second link to a
// file through which it could still write the file.
pub(crate) fn guard(path: PathBuf, kind: Kind) -> (PathBuf, File) {
    // An existing entry is fine and the checks below catch every other failure.
    create(&path, kind);
    let euid = geteuid().as_raw();

    let Some(file) = hold(&path).filter(|file| {
        file.metadata().is_ok_and(|meta| {
            meta.uid() == euid
                && match kind {
                    Kind::Dir => meta.is_dir(),
                    Kind::File => meta.is_file() && meta.nlink() == 1,
                }
        })
    }) else {
        let kind = match kind {
            Kind::Dir => "directory",
            Kind::File => "file with a single link",
        };

        fatal(&format!(
            "{path:?} is a symlink, was replaced while it was checked, or is not a {kind} owned by \
             you."
        ));
    };

    (path, file)
}

pub(crate) fn identify(held: Vec<(PathBuf, File)>) -> Vec<(PathBuf, u64, u64, File)> {
    let held: Vec<_> = held
        .into_iter()
        .map(|(path, file)| {
            let Ok(meta) = file.metadata() else {
                fatal(&format!(
                    "cannot read {path:?} after holding it; launch again."
                ));
            };

            (path, meta.dev(), meta.ino(), file)
        })
        .collect();

    // check could match both paths against one mount and leave the other bind unchecked.
    for (later, (path, dev, ino, _)) in held.iter().enumerate() {
        if let Some((earlier, ..)) = held[..later]
            .iter()
            .find(|(_, other_dev, other_ino, _)| (other_dev, other_ino) == (dev, ino))
        {
            fatal(&format!(
                "{earlier:?} and {path:?} are the same file; each path may be bound only once."
            ));
        }
    }

    held
}

pub(crate) fn is_socket(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.file_type().is_socket())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::symlink;
    use std::{env, process};

    #[test]
    fn holds_a_path_or_its_final_symlink_but_not_a_path_through_a_symlink() {
        // CARGO_TARGET_TMPDIR is set only for integration tests.
        let dir = fs::canonicalize(env::temp_dir())
            .unwrap()
            .join(format!("claude-jail-hold-{}", process::id()));

        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("real/sub")).unwrap();
        symlink(dir.join("real"), dir.join("link")).unwrap();

        let held = ["real", "link", "link/sub"]
            .map(|name| hold(&dir.join(name)).map(|file| file.metadata().unwrap().ino()));
        let expected = [
            fs::metadata(dir.join("real")).ok().map(|meta| meta.ino()),
            fs::symlink_metadata(dir.join("link"))
                .ok()
                .map(|meta| meta.ino()),
            None,
        ];

        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(held, expected);
    }

    #[test]
    fn creates_an_entry_only_below_a_real_parent_and_replaces_nothing() {
        let dir = fs::canonicalize(env::temp_dir())
            .unwrap()
            .join(format!("claude-jail-create-{}", process::id()));

        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("real")).unwrap();
        fs::create_dir(dir.join("other")).unwrap();
        fs::write(dir.join("real/existing"), "kept").unwrap();
        symlink(dir.join("other"), dir.join("link")).unwrap();
        symlink(dir.join("other"), dir.join("real/planted-file")).unwrap();
        symlink(dir.join("other"), dir.join("real/planted-dir")).unwrap();
        fs::create_dir(dir.join("real/existing-dir")).unwrap();
        fs::write(dir.join("real/existing-dir/inside"), "").unwrap();

        let through_link = create(&dir.join("link/file"), Kind::File).is_none();
        let _ = create(&dir.join("link/dir"), Kind::Dir);
        let existing = create(&dir.join("real/existing"), Kind::File).is_none();
        let written = create(&dir.join("real/file"), Kind::File)
            .is_some_and(|mut file| file.write_all(b"new").is_ok());
        let _ = create(&dir.join("real/dir"), Kind::Dir);
        let planted_file = create(&dir.join("real/planted-file"), Kind::File).is_none();
        let planted_dir = create(&dir.join("real/planted-dir"), Kind::Dir).is_none();
        let _ = create(&dir.join("real/existing-dir"), Kind::Dir);

        let is_link =
            |name: &str| fs::symlink_metadata(dir.join(name)).is_ok_and(|meta| meta.is_symlink());
        let links = (is_link("real/planted-file"), is_link("real/planted-dir"));
        let inside = dir.join("real/existing-dir/inside").exists();
        let other = fs::read_dir(dir.join("other")).unwrap().count();
        let kept = fs::read_to_string(dir.join("real/existing")).unwrap();
        let file = fs::read_to_string(dir.join("real/file")).unwrap();
        let is_dir = fs::symlink_metadata(dir.join("real/dir")).is_ok_and(|meta| meta.is_dir());

        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            (through_link, existing, written, is_dir),
            (true, true, true, true),
            "through_link, existing, written, is_dir"
        );
        assert_eq!(
            (planted_file, planted_dir, links, inside),
            (true, true, (true, true), true),
            "planted_file, planted_dir, links, inside"
        );
        assert_eq!((other, kept.as_str(), file.as_str()), (0, "kept", "new"));
    }
}
