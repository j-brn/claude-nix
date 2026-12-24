//! The private tmux session in which a host prompt can take over the terminal.

use std::ffi::OsStr;
use std::fs::DirBuilder;
use std::io::IsTerminal;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::Path;
use std::process::Command;
use std::{env, fs, io};

use nix::unistd::geteuid;

/// The variables that lead to the launcher's private tmux.
pub const TMUX_ENV: [&str; 5] = [
    "TMUX",
    "TMUX_PANE",
    "CLAUDE_JAIL_TMUX",
    "CLAUDE_PROMPT_DISPLAY",
    "CLAUDE_PROMPT_ORIGIN",
];

/// The prompt mode from `CLAUDE_PROMPT` (empty counts as unset) or `configured`, when it is
/// `terminal` or `dialog`.
pub fn prompt_mode(configured: &str) -> Option<String> {
    let prompt = env::var_os("CLAUDE_PROMPT")
        .filter(|value| !value.is_empty())
        .map_or(configured.into(), |value| {
            value.to_string_lossy().into_owned()
        });

    matches!(prompt.as_str(), "terminal" | "dialog").then_some(prompt)
}

/// Whether to run again in a private tmux: prompt mode `terminal`, not already inside one, and
/// stdin, stdout and stderr all terminals.
pub fn wraps(prompt: &str) -> bool {
    prompt == "terminal"
        && env::var_os("CLAUDE_JAIL_TMUX").is_none_or(|value| value.is_empty())
        && io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && io::stderr().is_terminal()
}

/// The tmux command that starts a session on a private server socket in `<runtime>/claude-tmux`,
/// after sweeping stale sockets and argument files there. The caller appends the command to run.
///
/// # Errors
///
/// Fails when that directory is not private to this user.
pub fn private_tmux(
    tmux: impl AsRef<OsStr>,
    conf: &str,
    runtime: &Path,
    pid: u32,
) -> Result<Command, String> {
    let dir = runtime.join("claude-tmux");

    if !private_dir(&dir) {
        return Err(format!(
            "{dir:?} is not a directory of yours that only you can access; fix it, or launch \
             with CLAUDE_PROMPT=dialog."
        ));
    }

    sweep(&dir, pid);

    let mut command = Command::new(tmux);

    command
        .args(["-u", "-S"])
        .arg(dir.join(format!("{pid}.sock")))
        .args(["-f", conf, "new-session", "-e", "CLAUDE_JAIL_TMUX=1"]);

    Ok(command)
}

/// Whether `dir` is a directory of this user that only it can access, creating it when missing.
pub fn private_dir(dir: &Path) -> bool {
    // An existing directory is fine and the check below catches every other failure.
    let _ = DirBuilder::new().mode(0o700).create(dir);

    fs::symlink_metadata(dir).is_ok_and(|meta| {
        meta.is_dir() && meta.uid() == geteuid().as_raw() && meta.mode() & 0o077 == 0
    })
}

// A file named after `pid` itself was left by an earlier process.
fn sweep(dir: &Path, pid: u32) {
    for path in fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
    {
        let stale = path
            .extension()
            .is_some_and(|extension| extension == "sock" || extension == "args")
            && path
                .file_stem()
                .and_then(OsStr::to_str)
                .is_some_and(|stem| {
                    !stem.is_empty()
                        && stem.bytes().all(|byte| byte.is_ascii_digit())
                        && (stem == pid.to_string() || !Path::new("/proc").join(stem).exists())
                });

        if stale {
            let _ = fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process;

    use super::*;

    #[test]
    fn private_tmux_starts_a_session_on_its_own_socket() {
        let runtime = fs::canonicalize(env::temp_dir())
            .unwrap()
            .join(format!("host-service-tmux-{}", process::id()));

        let _ = fs::remove_dir_all(&runtime);
        fs::create_dir(&runtime).unwrap();

        let command = private_tmux("/store/tmux", "/store/tmux.conf", &runtime, 7).unwrap();
        let argv: Vec<_> = [command.get_program()]
            .into_iter()
            .chain(command.get_args())
            .map(|arg| arg.to_str().unwrap().to_owned())
            .collect();

        fs::remove_dir_all(&runtime).unwrap();
        assert_eq!(
            argv,
            [
                "/store/tmux",
                "-u",
                "-S",
                &format!("{}/claude-tmux/7.sock", runtime.display()),
                "-f",
                "/store/tmux.conf",
                "new-session",
                "-e",
                "CLAUDE_JAIL_TMUX=1",
            ]
        );
    }

    #[test]
    fn private_dir_refuses_a_symlink_or_an_open_directory() {
        let base = fs::canonicalize(env::temp_dir())
            .unwrap()
            .join(format!("host-service-private-{}", process::id()));
        let (target, link, open) = (base.join("target"), base.join("link"), base.join("open"));

        let _ = fs::remove_dir_all(&base);
        fs::create_dir(&base).unwrap();
        DirBuilder::new().mode(0o700).create(&target).unwrap();
        symlink(&target, &link).unwrap();
        fs::create_dir(&open).unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();

        let refused = (private_dir(&link), private_dir(&open));
        let target_accepted = private_dir(&target);

        fs::remove_dir_all(&base).unwrap();
        assert_eq!(refused, (false, false));
        assert!(target_accepted);
    }

    #[test]
    fn sweep_removes_files_of_dead_launchers_and_its_own() {
        let dir = fs::canonicalize(env::temp_dir())
            .unwrap()
            .join(format!("host-service-sweep-{}", process::id()));
        let live = std::os::unix::process::parent_id();
        let names = [
            "999999999.sock".to_owned(),
            "999999999.args".into(),
            "7.args".into(),
            format!("{live}.sock"),
            format!("{live}.args"),
            "999999999.other".into(),
            "x999999999.args".into(),
        ];

        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();

        for name in &names {
            fs::write(dir.join(name), "").unwrap();
        }

        sweep(&dir, 7);

        let kept = names.clone().map(|name| dir.join(name).exists());

        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(kept, [false, false, false, true, true, true, true]);
    }
}
