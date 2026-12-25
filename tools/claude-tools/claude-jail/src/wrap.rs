//! Running the launcher again in a private tmux server, with the session's arguments in a file.

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process;

use crate::config::Config;
use crate::exit::{fail, fatal};

// The arguments travel in a file, so tmux's command parser never sees them.
pub(crate) fn wrap(
    config: &Config,
    runtime: &Path,
    exe: &Path,
    config_path: &Path,
    args: &[OsString],
    git_root: &Path,
    home: &Path,
) -> ! {
    let pid = process::id();
    let mut command = host_service::private_tmux(&config.tmux, &config.tmux_conf, runtime, pid)
        .unwrap_or_else(|e| fatal(&e));
    let file = runtime.join("claude-tmux").join(format!("{pid}.args"));

    if let Err(e) = write_args(&file, args) {
        fail(&format!("{}: {e}", file.display()));
    }

    let mut args_file = OsString::from("CLAUDE_JAIL_ARGS=");

    args_file.push(&file);

    let e = command
        .arg("-e")
        .arg(args_file)
        .arg("--")
        .arg(exe)
        .arg(config_path)
        .args([";", "set-option", "-F"])
        .args(host_service::CLAUDE_PANE)
        .args([";", "set-option", host_service::CLAUDE_NAME])
        .arg(host_service::tmux_word(host_service::session_name(
            git_root, home,
        )))
        .args([";", "set-option", "mouse", "on"])
        .exec();

    let _ = fs::remove_file(&file);
    eprintln!("claude-jail: {}: {e}", config.tmux);
    process::exit(127);
}

fn write_args(file: &Path, args: &[OsString]) -> io::Result<()> {
    let bytes: Vec<u8> = args
        .iter()
        .flat_map(|arg| arg.as_bytes().iter().chain(b"\0"))
        .copied()
        .collect();

    write_private(file, &bytes)
}

/// Writes `bytes` to the new file `file`, which only this user can read.
pub(crate) fn write_private(file: &Path, bytes: &[u8]) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)?
        .write_all(bytes)
}

pub(crate) fn read_args(runtime: &Path, path: &Path) -> Result<Vec<OsString>, String> {
    let dir = runtime.join("claude-tmux");

    if path.parent() != Some(&*dir) || path.extension() != Some(OsStr::new("args")) {
        return Err(format!(
            "CLAUDE_JAIL_ARGS {path:?} is not an arguments file in {dir:?}."
        ));
    }

    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;

    fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;

    bytes
        .split_inclusive(|&byte| byte == 0)
        .map(|arg| Some(OsStr::from_bytes(arg.strip_suffix(b"\0")?).to_owned()))
        .collect::<Option<_>>()
        .ok_or_else(|| {
            format!(
                "{}: the last argument does not end in a NUL byte.",
                path.display()
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::os::unix::fs::MetadataExt;
    use std::path::PathBuf;
    use std::process::Command;

    /// A directory with the socket of a tmux server, both gone when the test ends.
    struct ServerDir(PathBuf);

    impl ServerDir {
        fn tmux(&self) -> Command {
            let mut command = Command::new("tmux");

            command
                .arg("-uS")
                .arg(self.0.join("sock"))
                .args(["-f", "/dev/null"])
                .env_remove("TMUX");

            command
        }
    }

    impl Drop for ServerDir {
        fn drop(&mut self) {
            let _ = self.tmux().arg("kill-server").output();
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn arguments_file_round_trips_and_is_private() {
        let runtime = fs::canonicalize(env::temp_dir())
            .unwrap()
            .join(format!("claude-jail-args-{}", process::id()));
        let dir = runtime.join("claude-tmux");
        let file = dir.join("7.args");
        let args = [
            OsString::from("a;"),
            "x y".into(),
            "".into(),
            "line\nbreak".into(),
            OsStr::from_bytes(b"\xff\xfe").to_owned(),
        ];

        let _ = fs::remove_dir_all(&runtime);
        fs::create_dir(&runtime).unwrap();

        let private = host_service::private_tmux("tmux", "conf", &runtime, 7).is_ok();
        let dir_mode = fs::metadata(&dir).unwrap().mode() & 0o777;

        write_args(&file, &args).unwrap();

        let file_mode = fs::metadata(&file).unwrap().mode() & 0o777;
        let again = write_args(&file, &[]).is_err();
        let read = read_args(&runtime, &file);
        let removed = !file.exists();

        fs::write(&file, "a\0b").unwrap();

        let unterminated = read_args(&runtime, &file).is_err();

        fs::remove_dir_all(&runtime).unwrap();
        assert!(private);
        assert_eq!((dir_mode, file_mode), (0o700, 0o600));
        assert!(again);
        assert_eq!(read, Ok(args.to_vec()));
        assert!(removed);
        assert!(unterminated);
    }

    #[test]
    fn a_name_reaches_its_option_unharmed() {
        let names = [
            "a \"b\" 'c' $HOME ~",
            "a;b;",
            ";",
            "a\\;",
            "#{pid} #(id) #[x] ##",
            "-gu",
            "a\nb",
        ];

        for (i, name) in names.into_iter().enumerate() {
            // A server that was told to end can still take the next call on its socket.
            let dir = format!("claude-jail-name-{}-{i}", process::id());
            let dir = ServerDir(env::temp_dir().join(dir));

            let _ = fs::remove_dir_all(&dir.0);
            fs::create_dir(&dir.0).unwrap();

            let args: [&OsStr; 13] = [
                "new-session".as_ref(),
                "-d".as_ref(),
                "--".as_ref(),
                "sleep".as_ref(),
                "1000".as_ref(),
                ";".as_ref(),
                "set-option".as_ref(),
                host_service::CLAUDE_NAME.as_ref(),
                &host_service::tmux_word(name),
                ";".as_ref(),
                "show-options".as_ref(),
                "-v".as_ref(),
                host_service::CLAUDE_NAME.as_ref(),
            ];
            let output = dir.tmux().args(args).output().unwrap();

            assert!(output.status.success(), "{output:?}");
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                format!("{name}\n")
            );
        }
    }

    #[test]
    fn arguments_file_outside_the_directory_is_refused() {
        let runtime = Path::new("/run/user/1000");

        for path in [
            "/run/user/1000/7.args",
            "/run/user/1000/claude-tmux/sub/7.args",
            "/run/user/1000/claude-tmux/../claude-tmux/7.args",
            "/run/user/1000/claude-tmux/7.sock",
            "/run/user/1000/claude-tmux/7",
            "claude-tmux/7.args",
        ] {
            assert!(
                read_args(runtime, Path::new(path))
                    .is_err_and(|e| e.starts_with("CLAUDE_JAIL_ARGS ")),
                "{path}"
            );
        }
    }
}
