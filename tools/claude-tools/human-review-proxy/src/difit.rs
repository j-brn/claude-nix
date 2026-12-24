//! difit as the proxy's child: starting it, copying its output and ending the process with it.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, mpsc};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

static CHILD: OnceLock<Pid> = OnceLock::new();
/// Set once the result line is on its way; difit exiting after that is no failure.
pub(crate) static FINISHING: AtomicBool = AtomicBool::new(false);

/// Kills difit and ends the process with `code`.
pub(crate) fn exit(code: i32) -> ! {
    if let Some(&child) = CHILD.get() {
        // ESRCH only means difit is gone already.
        let _ = kill(child, Signal::SIGTERM);
    }

    process::exit(code)
}

pub(crate) fn fail(message: &str) -> ! {
    // A closed stderr must not stop the exit, so the write error is ignored.
    let _ = writeln!(io::stderr(), "human-review-proxy: {message}");
    exit(1)
}

/// Runs `difit`, node with the difit script, on loopback `port`, with `diff` on its stdin, and waits
/// for its start banner; difit exiting later ends the process.
pub(crate) fn start(mut difit: Command, port: u16, diff: File) -> Result<()> {
    let mut child = difit
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .args(["--no-open", "--keep-alive", "--clean", "-"])
        .stdin(diff)
        .stdout(Stdio::piped())
        .spawn()
        .context("starting difit")?;

    let pid = Pid::from_raw(i32::try_from(child.id())?);

    CHILD.get_or_init(|| pid);

    let stdout = child.stdout.take().context("difit has no stdout pipe")?;
    let (ready, banner) = mpsc::channel();

    host_service::spawn(move || copy_output(stdout, &ready))?;
    host_service::spawn(move || {
        let status = child
            .wait()
            .map_or_else(|e| e.to_string(), |s| s.to_string());

        if !FINISHING.load(Ordering::SeqCst) {
            fail(&format!("difit exited ({status})"));
        }
    })?;

    match banner.recv_timeout(STARTUP_TIMEOUT) {
        Ok(started) if started == port => Ok(()),
        Ok(started) => bail!("difit came up on port {started} instead of {port}"),
        Err(mpsc::RecvTimeoutError::Timeout) => bail!("difit did not report its port within 30 s"),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            bail!("difit closed its output before it reported its port")
        }
    }
}

fn banner_port(line: &[u8]) -> Option<u16> {
    let line = String::from_utf8_lossy(line);
    let (_, port) = line.split_once("difit server started on http://127.0.0.1:")?;

    port.trim_end().parse().ok()
}

fn copy_output(stdout: impl Read, ready: &mpsc::Sender<u16>) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();

    loop {
        line.clear();

        if !matches!(reader.read_until(b'\n', &mut line), Ok(1..)) {
            return;
        }

        // stderr is where this would be reported, so a failed write there is dropped.
        let _ = io::stderr().write_all(&line);

        if let Some(port) = banner_port(&line) {
            // Nobody listens once the proxy is up.
            let _ = ready.send(port);
        }
    }
}
