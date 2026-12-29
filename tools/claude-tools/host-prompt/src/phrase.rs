//! The personal phrase that tells the real unlock screen from one that a jail draws.

use std::io;
use std::path::Path;

use host_service::job::read_private;
use host_service::printable;

const LIMIT: usize = 200;

/// Reads the phrase in the file `path`: one line of 1 to 200 printable ASCII characters, with or
/// without a line break at its end.
///
/// # Errors
///
/// Fails when `path` is a symlink or no regular file, is not owned by this user, gives the group or
/// others any permission, or holds anything but such a line. No error quotes what the file holds.
pub fn read_phrase(path: &Path) -> io::Result<String> {
    let text = read_private(path, LIMIT as u64 + 1)?;
    let line = text.strip_suffix(b"\n").unwrap_or(&text);

    if line.len() > LIMIT || !printable(line) || line.iter().all(|&b| b == b' ') {
        return Err(io::Error::other(
            "not one line of 1 to 200 printable ASCII characters",
        ));
    }

    String::from_utf8(line.to_vec()).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;
    use std::{env, fs};

    use nix::sys::stat::Mode;
    use nix::unistd::mkfifo;
    use test_support::unique;

    use super::*;

    fn dir() -> PathBuf {
        let dir = env::temp_dir().join(unique("host-prompt-phrase"));

        fs::create_dir(&dir).unwrap();

        dir
    }

    fn file(text: &[u8], mode: u32) -> PathBuf {
        let path = dir().join("phrase");

        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();

        path
    }

    #[test]
    fn reads_one_line_with_or_without_its_break() {
        let longest = "x".repeat(200);

        for (text, phrase) in [
            ("blue heron ~ 42\n", "blue heron ~ 42"),
            ("blue heron", "blue heron"),
            (&(longest.clone() + "\n"), &longest),
            (&longest, &longest),
        ] {
            assert_eq!(read_phrase(&file(text.as_bytes(), 0o600)).unwrap(), phrase);
        }
    }

    #[test]
    fn refuses_anything_but_one_printable_line() {
        for text in [
            &b""[..],
            b"\n",
            b"   \n",
            b"two\n\n",
            b"two\nlines\n",
            b"tab\there",
            b"line\r\n",
            b"\x1b[2J",
            "blå hejre".as_bytes(),
            "x".repeat(201).as_bytes(),
            "x".repeat(4096).as_bytes(),
        ] {
            assert!(read_phrase(&file(text, 0o600)).is_err(), "{text:?}");
        }
    }

    #[test]
    fn refuses_a_file_that_others_can_use_or_replace() {
        for mode in [0o640, 0o604, 0o620, 0o601] {
            assert!(read_phrase(&file(b"heron", mode)).is_err(), "{mode:o}");
        }

        let link = dir().join("link");
        let fifo = dir().join("fifo");

        symlink(file(b"heron", 0o600), &link).unwrap();
        mkfifo(&fifo, Mode::S_IRUSR | Mode::S_IWUSR).unwrap();

        assert!(read_phrase(&link).is_err());
        assert!(read_phrase(&fifo).is_err());
        assert!(read_phrase(&dir()).is_err());
        assert!(read_phrase(&dir().join("missing")).is_err());
    }
}
