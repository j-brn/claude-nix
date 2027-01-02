//! Child processes that inherit no descriptors and stop at a deadline.

use std::env;
use std::ffi::OsString;
use std::io::Read;
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};
use std::{io, thread};

use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

/// Runs `command` with stdin closed and returns its exit status with the first `limit` bytes
/// of its stdout, or `None` when it could not start or was killed at `deadline`.
pub fn wait(
    command: &mut Command,
    deadline: Instant,
    limit: usize,
) -> Option<(ExitStatus, Vec<u8>)> {
    wait_fed(command, Stdio::null(), deadline, limit)
}

/// Like [`wait`], with `stdin` for the command to read. Nothing writes to it meanwhile, so it has to
/// be a file that holds the whole input.
pub fn wait_fed(
    command: &mut Command,
    stdin: impl Into<Stdio>,
    deadline: Instant,
    limit: usize,
) -> Option<(ExitStatus, Vec<u8>)> {
    command.stdin(stdin).stdout(Stdio::piped());
    // SAFETY: the closure runs between fork and exec and only calls close_range.
    unsafe {
        command.pre_exec(|| {
            close_inherited();
            Ok(())
        });
    }

    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take().expect("stdout is piped");

    // Nonblocking, so a descendant that keeps the pipe open cannot stall the read.
    let _ = fcntl(&stdout, FcntlArg::F_SETFL(OFlag::O_NONBLOCK));

    let mut out = Vec::new();

    loop {
        let exited = child.try_wait();
        let room = u64::try_from(limit - out.len()).unwrap_or(0);

        // Drained while waiting, so a child with more output than the pipe holds can exit; one
        // pass discards at most 64 KiB, so a child that never stops still meets the deadline.
        let _ = stdout.by_ref().take(room).read_to_end(&mut out);

        if out.len() == limit {
            let _ = io::copy(&mut stdout.by_ref().take(64 * 1024), &mut io::sink());
        }

        match exited {
            Ok(Some(status)) => return Some((status, out)),
            Ok(None) if Instant::now() < deadline => {
                let pass = Instant::now() + Duration::from_millis(50);

                // Woken by output, so the read keeps pace with a child that fills the pipe. An
                // error only ends the wait early, and the sleep below covers it.
                let mut fds = [PollFd::new(stdout.as_fd(), PollFlags::POLLIN)];
                let _ = poll(&mut fds, PollTimeout::from(50u16));

                // A closed, empty pipe polls ready at once; sleep out the pass instead of spinning.
                if !fds[0]
                    .revents()
                    .is_some_and(|r| r.contains(PollFlags::POLLIN))
                {
                    thread::sleep(pass.saturating_duration_since(Instant::now()));
                }
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();

                return None;
            }
        }
    }
}

/// Takes every `LD_*` variable from `command`, since one can name a directory that a jail can write
/// to, from which the dynamic linker would load code into the host's program.
pub fn without_ld(command: &mut Command) -> &mut Command {
    let names: Vec<OsString> = env::vars_os()
        .map(|(name, _)| name)
        .chain(command.get_envs().map(|(name, _)| name.to_owned()))
        .filter(|name| name.as_bytes().starts_with(b"LD_"))
        .collect();

    for name in names {
        command.env_remove(name);
    }

    command
}

/// The prefix under which [`set_aside_ld`] keeps an `LD_*` variable, which the dynamic linker ignores.
pub const LD_COPY_PREFIX: &str = "CLAUDE_JAIL_PASS_";

/// Removes every `LD_*` variable and every copy of one from the process's own environment, so that
/// no program it starts inherits them.
///
/// # Safety
///
/// The process has no other thread, which could use the environment at the same time.
pub unsafe fn drop_ld() {
    let copy = format!("{LD_COPY_PREFIX}LD_");

    for (name, _) in env::vars_os() {
        if name.as_bytes().starts_with(b"LD_") || name.as_bytes().starts_with(copy.as_bytes()) {
            // SAFETY: the caller promises that there is no other thread.
            unsafe { env::remove_var(name) };
        }
    }
}

/// Renames every `LD_*` variable of the process's own environment to its name after
/// [`LD_COPY_PREFIX`], so that no program it starts loads code from what one names and the jail
/// launcher can still pass the value into the jail. A copy without its variable stays.
///
/// # Safety
///
/// The process has no other thread, which could use the environment at the same time.
pub unsafe fn set_aside_ld() {
    for (name, value) in env::vars_os() {
        if name.as_bytes().starts_with(b"LD_") {
            let mut copy = OsString::from(LD_COPY_PREFIX);

            copy.push(&name);
            // SAFETY: the caller promises that there is no other thread.
            unsafe {
                env::set_var(copy, value);
                env::remove_var(name);
            }
        }
    }
}

/// Marks every descriptor from 3 up close-on-exec; async-signal-safe, for `pre_exec` hooks.
/// On a kernel without `close_range` it does nothing and the descriptors stay inherited.
pub fn close_inherited() {
    // SAFETY: close_range only changes descriptor flags and touches no memory.
    unsafe {
        libc::close_range(
            3,
            libc::c_uint::MAX,
            libc::CLOSE_RANGE_CLOEXEC as libc::c_int,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::io::Write;
    use std::path::Path;

    use super::*;

    #[test]
    fn every_binary_that_starts_host_programs_clears_ld_variables() {
        let keeps = [
            (
                "agent-sweep-worker/src/bin/agent-sweep-jobs.rs",
                "starts no program",
            ),
            ("agent-sweep-worker/src/main.rs", "runs for no session"),
            ("claude-task/src/bin/task-launch.rs", "runs in the jail"),
            ("claude-task/src/bin/task-status.rs", "runs in the jail"),
            ("design-review-server/src/main.rs", "runs in a container"),
            ("gateway-stats/src/main.rs", "starts no program"),
            (
                "github-mcp-filter/src/bin/claude-github.rs",
                "runs in the jail",
            ),
            ("host-exec/src/bin/host-run.rs", "runs in the jail"),
            ("host-exec/src/bin/jail-job.rs", "runs in the jail"),
            ("human-review-proxy/src/main.rs", "runs in a container"),
            ("mcp-filter/src/main.rs", "starts no program"),
            ("net-confine/src/main.rs", "runs for no session"),
            ("review-relay/src/main.rs", "starts no program"),
            ("ssh-filter/src/bin/claude-git-ssh.rs", "runs in the jail"),
            ("usage-hub/src/main.rs", "starts no program"),
        ];
        let tools = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut found = Vec::new();

        for tool in fs::read_dir(tools).unwrap() {
            let src = tool.unwrap().path().join("src");
            let bins = fs::read_dir(src.join("bin")).into_iter().flatten();

            for path in bins
                .map(|bin| bin.unwrap().path())
                .chain([src.join("main.rs")])
            {
                let Ok(code) = fs::read_to_string(&path) else {
                    continue;
                };

                if !code.contains("host_service::drop_ld()")
                    && !code.contains("host_service::set_aside_ld()")
                {
                    let name = path.strip_prefix(tools).unwrap();

                    found.push(name.to_str().unwrap().to_owned());
                }
            }
        }

        found.sort();
        assert_eq!(found, keeps.map(|(binary, _)| binary));
    }

    #[test]
    fn wait_fed_gives_the_command_its_input() {
        let (mut input, path) = {
            let path = env::temp_dir().join(test_support::unique("host-service-input"));

            (File::create_new(&path).unwrap(), path)
        };

        input.write_all(&[b'x'; 200_000]).unwrap();

        let (status, out) = wait_fed(
            Command::new(test_support::bash()).args(["-c", "wc -c"]),
            File::open(&path).unwrap(),
            Instant::now() + Duration::from_secs(30),
            100,
        )
        .unwrap();

        fs::remove_file(&path).unwrap();
        assert!(status.success());
        assert_eq!(out, b"200000\n");
    }

    #[test]
    fn wait_keeps_the_output_whole_up_to_its_limit() {
        let numbers: String = (1..=200_000).map(|i| format!("{i}\n")).collect();
        let seq = |limit| {
            wait(
                Command::new(test_support::bash()).args(["-c", "seq 200000"]),
                Instant::now() + Duration::from_secs(30),
                limit,
            )
            .unwrap()
        };

        for _ in 0..3 {
            let (status, out) = seq(4 << 20);

            assert!(status.success());
            assert!(
                out == numbers.as_bytes(),
                "{} of {}",
                out.len(),
                numbers.len()
            );
        }

        let (status, out) = seq(1000);

        assert!(status.success());
        assert_eq!(out, numbers.as_bytes()[..1000]);
    }
}
