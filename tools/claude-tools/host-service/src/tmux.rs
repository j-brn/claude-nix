//! The private tmux session in which a host prompt can take over the terminal.

use std::ffi::{OsStr, OsString};
use std::fs::DirBuilder;
use std::io::IsTerminal;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs, io};

use nix::unistd::geteuid;

/// The variables of the launcher's private tmux session, most of which lead to its server.
pub const TMUX_ENV: [&str; 6] = [
    "TMUX",
    "TMUX_PANE",
    "CLAUDE_JAIL_TMUX",
    "CLAUDE_JAIL_DIR",
    "CLAUDE_PROMPT_DISPLAY",
    "CLAUDE_PROMPT_ORIGIN",
];

/// The option and value that name the pane of a new session as Claude's, whose exit ends the
/// session. `set-option -F` sets them after the command to run in the same tmux call, so tmux
/// knows the pane before it can see it exit.
pub const CLAUDE_PANE: [&str; 2] = ["@claude-pane", "#{pane_id}"];

/// The option that holds the name `claude-attach` lists an ordinary session under. The launcher sets
/// it, since a jail can change what a later look at the repository finds.
pub const CLAUDE_NAME: &str = "@claude-name";

/// The name `claude-attach` lists the sessions and jobs in `root` under: its base name, and below
/// another repository that of the outermost one before it.
///
/// A jail can create any `.git` below its own root, so what `root` itself holds does not count, and
/// neither does a repository in between.
pub fn session_name(root: &Path, home: &Path) -> OsString {
    root.ancestors()
        .skip(1)
        .take_while(|dir| *dir != home && dir.starts_with(home))
        .filter(|dir| {
            dir.join(".git")
                .symlink_metadata()
                .is_ok_and(|meta| meta.is_dir())
        })
        .last()
        .and_then(Path::file_name)
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(root.file_name().unwrap_or_default())
        .into()
}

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
/// after sweeping stale sockets and argument files there. The caller appends the command to run
/// and the `set-option` of [`CLAUDE_PANE`].
///
/// # Errors
///
/// Fails when that directory is not private to this user, a running server has the socket of
/// `pid`, or the current directory is gone.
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

    sweep(&dir, pid)?;

    let cwd = env::current_dir().map_err(|e| format!("current directory: {e}"))?;
    let mut command = Command::new(tmux);

    command
        .args(["-u", "-S"])
        .arg(dir.join(format!("{pid}.sock")))
        .args(["-f", conf, "new-session", "-e", "CLAUDE_JAIL_TMUX=1", "-e"])
        .arg(launch_dir(&cwd));

    Ok(command)
}

/// The value of `new-session -e` that names the canonical launch directory `dir` to the host
/// shell of the session.
pub fn launch_dir(dir: &Path) -> OsString {
    let mut value = OsString::from("CLAUDE_JAIL_DIR=");

    value.push(dir);
    tmux_word(value)
}

/// `word` as an argument that tmux takes literally: it ends a command at an argument that ends in
/// `;`, unless a backslash is before it.
pub fn tmux_word(word: impl Into<OsString>) -> OsString {
    let mut bytes = word.into().into_vec();

    if bytes.last() == Some(&b';') {
        bytes.insert(bytes.len() - 1, b'\\');
    }

    OsString::from_vec(bytes)
}

/// Whether `dir` is a directory of this user that only it can access, creating it when missing.
pub fn private_dir(dir: &Path) -> bool {
    // An existing directory is fine and the check below catches every other failure.
    let _ = DirBuilder::new().mode(0o700).create(dir);

    fs::symlink_metadata(dir).is_ok_and(|meta| {
        meta.is_dir() && meta.uid() == geteuid().as_raw() && meta.mode() & 0o077 == 0
    })
}

// Files named after `pid` itself were left by an earlier process. A server outlives the client
// it is named after, so its socket is stale only once nothing listens on it. A starting server
// does not listen yet either, but its client still runs, so that is checked first.
fn sweep(dir: &Path, pid: u32) -> Result<(), String> {
    for path in fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
    {
        let Some(stem) = path
            .file_stem()
            .and_then(OsStr::to_str)
            .filter(|stem| !stem.is_empty() && stem.bytes().all(|byte| byte.is_ascii_digit()))
        else {
            continue;
        };
        let own = stem == pid.to_string();

        if !own && Path::new("/proc").join(stem).exists() {
            continue;
        }

        let stale = match path.extension().and_then(OsStr::to_str) {
            Some("args") => true,
            Some("sock") => match UnixStream::connect(&path) {
                Ok(_) if own => {
                    return Err(format!(
                        "{path:?} belongs to a session that is still running; launch again."
                    ));
                }
                Ok(_) => false,
                Err(e) => e.kind() == io::ErrorKind::ConnectionRefused,
            },
            _ => false,
        };

        if stale {
            let _ = fs::remove_file(&path);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::os::unix::net::UnixListener;
    use std::process;

    use nix::sys::socket::{AddressFamily, SockFlag, SockType, UnixAddr, bind, socket};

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
                "-e",
                &format!("CLAUDE_JAIL_DIR={}", env::current_dir().unwrap().display()),
            ]
        );
    }

    #[test]
    fn launch_dir_escapes_only_a_final_semicolon() {
        for (dir, value) in [
            ("/a;b #{pid}", "CLAUDE_JAIL_DIR=/a;b #{pid}"),
            ("/a;", "CLAUDE_JAIL_DIR=/a\\;"),
            ("/a\\;", "CLAUDE_JAIL_DIR=/a\\\\;"),
        ] {
            assert_eq!(launch_dir(Path::new(dir)), value);
        }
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

        sweep(&dir, 7).unwrap();

        let kept = names.clone().map(|name| dir.join(name).exists());

        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(kept, [false, false, false, true, true, true, true]);
    }

    #[test]
    fn sweep_removes_only_sockets_nothing_listens_on() {
        let dir = fs::canonicalize(env::temp_dir())
            .unwrap()
            .join(format!("host-service-sockets-{}", process::id()));
        let parent = std::os::unix::process::parent_id();
        let sock = |name: u32| dir.join(format!("{name}.sock"));
        let (outlived, dead, looped) = (sock(999_999_997), sock(999_999_998), sock(999_999_999));
        let (own, starting) = (sock(7), sock(parent));

        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();

        let _outlived = UnixListener::bind(&outlived).unwrap();

        drop(UnixListener::bind(&dead).unwrap());
        drop(UnixListener::bind(&own).unwrap());
        // Connecting fails with another error than a refusal.
        symlink(&looped, &looped).unwrap();

        // Bound but not listening, as a server is for a moment while its client waits.
        let bound = socket(
            AddressFamily::Unix,
            SockType::Stream,
            SockFlag::empty(),
            None,
        )
        .unwrap();

        bind(bound.as_raw_fd(), &UnixAddr::new(&starting).unwrap()).unwrap();

        let swept = sweep(&dir, 7);
        let kept = [&outlived, &dead, &looped, &own, &starting]
            .map(|path| path.symlink_metadata().is_ok());
        let _own = UnixListener::bind(&own).unwrap();
        let refused = sweep(&dir, 7);
        let own_kept = own.exists();

        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(swept, Ok(()));
        assert_eq!(kept, [true, false, true, false, true]);
        assert_eq!(
            refused,
            Err(format!(
                "{own:?} belongs to a session that is still running; launch again."
            ))
        );
        assert!(own_kept);
    }
}
