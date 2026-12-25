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
    command.stdin(Stdio::null()).stdout(Stdio::piped());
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
    use super::*;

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
