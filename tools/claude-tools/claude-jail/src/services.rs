//! The host services a launch starts for its jail: the SSH agent filter, the host broker and
//! the GitHub filter.

use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io;
use std::num::NonZeroU32;
use std::os;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command, Stdio};
use std::thread;
use std::time::Duration;

use nix::fcntl::{Flock, FlockArg};
use nix::sys::prctl::set_pdeathsig;
use nix::sys::signal::Signal;

use crate::config::Config;
use crate::exit::fatal;
use crate::held::is_socket;
use crate::jail::{Jail, TICK};
use crate::root::GITHUB_PROXY;

/// The directory of the agent sockets and the approved pushes, in the runtime directory.
pub(crate) const SSH_DIR: &str = "claude-ssh";

/// What the SSH agent filter of a session gets from its launch.
pub(crate) struct SshAccess {
    pub(crate) upstream: OsString,
    pub(crate) relay: bool,
    /// The task or the jail unit whose approved pushes the session may use.
    pub(crate) scope: OsString,
    /// Whether the session may ask for that approval and revoke it.
    pub(crate) owner: bool,
}

impl SshAccess {
    /// The file of the approved pushes in the directory `dir` of the agent sockets.
    pub(crate) fn grant(&self, dir: &Path) -> PathBuf {
        dir.join("grants").join(&self.scope)
    }
}

pub(crate) fn start_ssh_filter(
    jail: &Jail,
    access: &SshAccess,
    git_root: &Path,
    dir: &Path,
    tmux: Option<&str>,
) -> (PathBuf, Option<PathBuf>) {
    let (config, unit) = (jail.config, &jail.unit);
    let agent_sock = dir.join(format!("{unit}.sock"));
    let fetch_sock = access.relay.then(|| dir.join(format!("{unit}-fetch.sock")));
    let mut filter = Command::new(&config.systemd_cat);

    filter
        .args(["-t", "claude-ssh-agent"])
        .arg(&config.ssh_filter);
    add_prompt(&mut filter, config, tmux)
        .arg("--known-hosts")
        .arg(&config.known_hosts)
        .arg("--push-grant")
        .arg(access.grant(dir))
        .args(access.owner.then_some("--push-grant-owner"))
        .args(
            config
                .ssh_agent_unlock
                .iter()
                .flat_map(|unlock| ["--unlock", unlock.as_str()]),
        )
        .args(
            config
                .ssh_agent_unlock
                .iter()
                .zip(&config.unlock_phrase_file)
                .flat_map(|(_, phrase)| ["--unlock-phrase", phrase]),
        )
        .args(fetch_sock.iter().flat_map(|sock| {
            [
                OsStr::new("--relay"),
                sock.as_os_str(),
                OsStr::new("--ssh"),
                OsStr::new(&config.ssh),
                OsStr::new("--ssh-config"),
                OsStr::new(&config.ssh_config),
            ]
        }))
        .arg(&jail.ssh_mode)
        .arg(&agent_sock)
        .arg(&access.upstream)
        .arg(unit)
        .arg(git_root);
    start_helper(
        filter,
        config.helper_timeout,
        &[agent_sock.as_path()]
            .into_iter()
            .chain(fetch_sock.as_deref())
            .collect::<Vec<_>>(),
        "the SSH agent filter did not start; see journalctl --user -t claude-ssh-agent.",
    );

    (agent_sock, fetch_sock)
}

pub(crate) fn start_host_broker(
    jail: &Jail,
    git_root: &Path,
    runtime: &Path,
    bind: &[PathBuf],
    tmux: Option<&str>,
    meta: Option<&OsStr>,
) -> PathBuf {
    let (config, unit) = (jail.config, &jail.unit);
    let host_sock = runtime
        .join("claude-host-exec")
        .join(format!("{unit}.sock"));
    let mut broker = Command::new(&config.systemd_cat);

    broker.args(["-t", "claude-host-exec", &config.host_exec, "serve"]);
    add_prompt(&mut broker, config, tmux)
        .arg("--bash")
        .arg(&config.bash)
        .arg("--launcher")
        .arg(&jail.exe)
        .arg("--config")
        .arg(&jail.config_path)
        .arg("--systemctl")
        .arg(&config.systemctl)
        .args(
            config
                .ssh_agent_unlock
                .iter()
                .zip(&config.unlock_phrase_file)
                .flat_map(|(unlock, phrase)| ["--unlock", unlock, "--unlock-phrase", phrase]),
        )
        .args(meta.into_iter().flat_map(|id| [OsStr::new("--meta"), id]))
        .arg(&host_sock)
        .arg(unit)
        .arg(git_root)
        .args(bind);
    start_helper(
        broker,
        config.helper_timeout,
        &[host_sock.as_path()],
        "the host command broker did not start; see journalctl --user -t claude-host-exec.",
    );

    host_sock
}

/// Starts the GitHub filter of a session and binds its socket, when the configuration names one.
pub(crate) fn start_github_filter(
    jail: &mut Jail,
    git_root: &Path,
    runtime: &Path,
    tmux: Option<&str>,
) {
    let (config, unit) = (jail.config, &jail.unit);
    let Some(program) = &config.github_mcp else {
        return;
    };
    let sock = runtime
        .join("claude-github-mcp")
        .join(format!("{unit}.sock"));
    let mut filter = Command::new(&config.systemd_cat);

    filter
        .args(["-t", "claude-github-mcp", program, "serve", "--server"])
        .arg(runtime.join("claude-github-server.sock"))
        .arg("--proxy")
        .arg(jail.home.join(GITHUB_PROXY));
    add_prompt(&mut filter, config, tmux);

    match jail.role.as_str() {
        "" => {}
        "meta" => {
            filter.arg("--meta").args(git_root.file_name());
        }
        // Only the child's filter refuses writes, so a role unknown here counts as one.
        _ => {
            filter.arg("--child");
        }
    }

    filter.arg(&sock).arg(unit);
    start_helper(
        filter,
        config.helper_timeout,
        &[sock.as_path()],
        "the GitHub filter did not start; see journalctl --user -t claude-github-mcp.",
    );
    jail.bind.push((sock.clone(), sock.clone()));
    jail.github_sock = sock;
}

fn add_prompt<'a>(helper: &'a mut Command, config: &Config, tmux: Option<&str>) -> &'a mut Command {
    helper
        .arg("--zenity")
        .arg(&config.zenity)
        .args(tmux.into_iter().flat_map(|tmux| ["--tmux", tmux]))
        .arg("--prompt-timeout")
        .arg(config.prompt_timeout.to_string())
}

/// Removes the approved pushes in `file`, under the lock with which ssh-filter replaces it.
pub(crate) fn remove_grant(file: &Path) {
    if matches!(fs::symlink_metadata(file), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        return;
    }

    let lock = file.with_file_name(".lock");
    let _held = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&lock)
        .and_then(|lock| Flock::lock(lock, FlockArg::LockExclusive).map_err(|(_, e)| e.into()))
        .unwrap_or_else(|e| fatal(&format!("cannot lock {}: {e}.", lock.display())));

    remove_stale(file);
}

/// Removes a file that an earlier launch with the same unit name may have left.
pub(crate) fn remove_stale(path: &Path) {
    if let Err(e) = fs::remove_file(path)
        && e.kind() != io::ErrorKind::NotFound
    {
        fatal(&format!("cannot remove {}: {e}.", path.display()));
    }
}

fn start_helper(mut helper: Command, timeout: NonZeroU32, socks: &[&Path], failure: &str) {
    let parent = process::id();

    for sock in socks {
        if let Some(dir) = sock.parent()
            && let Err(e) = DirBuilder::new().recursive(true).mode(0o700).create(dir)
        {
            eprintln!("claude-jail: {}: {e}", dir.display());
        }

        // A stale socket left in place would pass wait_socket while the new helper is dead.
        remove_stale(sock);
    }

    helper.stdin(Stdio::null()).env_remove("CLAUDE_JAIL_ARGS");
    // SAFETY: the hook runs between fork and exec and only calls async-signal-safe
    // prctl and getppid, building errors without allocating.
    unsafe {
        helper.pre_exec(move || {
            set_pdeathsig(Signal::SIGTERM)?;

            // The parent may have exited before prctl, when no signal would come.
            if os::unix::process::parent_id() != parent {
                return Err(io::ErrorKind::Other.into());
            }

            Ok(())
        });
    }

    let started = match helper.spawn() {
        Ok(mut child) => socks
            .iter()
            .all(|sock| wait_socket(sock, &mut child, timeout)),
        Err(e) => {
            eprintln!(
                "claude-jail: {}: {e}",
                helper.get_program().to_string_lossy()
            );
            false
        }
    };

    if !started {
        fatal(failure);
    }
}

fn wait_socket(sock: &Path, child: &mut Child, timeout: NonZeroU32) -> bool {
    let tries = Duration::from_secs(timeout.get().into()).as_millis() / TICK.as_millis();

    for _ in 0..tries {
        if is_socket(sock) {
            return true;
        }

        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }

        thread::sleep(TICK);
    }

    is_socket(sock)
}
