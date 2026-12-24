//! A served process and its log.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;

use crate::wait::{WAIT, wait_until};

/// The stdout lines of a served process, collected on a background thread.
pub struct Log {
    lines: Arc<Mutex<Vec<String>>>,
}

impl Log {
    /// Takes the piped stdout of `child` and collects its lines.
    pub fn capture(child: &mut Child) -> Self {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let stdout = child.stdout.take().unwrap();
        let sink = Arc::clone(&lines);

        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                sink.lock().unwrap().push(line);
            }
        });

        Self { lines }
    }

    /// The lines collected so far.
    pub fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    /// Whether `line` was logged within [`WAIT`] seconds.
    pub fn logged(&self, line: &str) -> bool {
        wait_until(|| self.lines().iter().any(|l| l == line), WAIT)
    }

    /// Whether `line` became the latest logged line within [`WAIT`] seconds.
    pub fn last_log(&self, line: &str) -> bool {
        wait_until(|| self.lines().last().is_some_and(|l| l == line), WAIT)
    }
}

/// The stderr of a server, collected on a background thread.
pub struct Stderr {
    text: Arc<Mutex<String>>,
    reader: Option<JoinHandle<()>>,
}

impl Stderr {
    fn capture(child: &mut Child) -> Self {
        let text = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&text);
        let stderr = child.stderr.take().unwrap();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                sink.lock().unwrap().push_str(&format!("{line}\n"));
            }
        });

        Self {
            text,
            reader: Some(reader),
        }
    }

    /// What was collected so far.
    pub fn text(&self) -> String {
        self.text.lock().unwrap().clone()
    }

    /// The collecting thread, which ends once stderr closes; it can be taken once.
    pub fn take_reader(&mut self) -> JoinHandle<()> {
        self.reader.take().unwrap()
    }

    fn port(&self, program: &str) -> Option<u16> {
        let text = self.text();
        let (_, rest) = text.split_once(&format!("{program}: listening on "))?;

        rest.lines().next()?.parse().ok()
    }
}

/// Spawns `command` with `env` on top, where an empty value removes the setting, and waits until
/// `program` has named its port on stderr or has exited, which leaves the port 0.
pub fn start_listening(
    command: &mut Command,
    program: &str,
    env: &[(&str, &str)],
) -> (Child, u16, Stderr) {
    for (name, value) in env {
        if value.is_empty() {
            command.env_remove(name);
        } else {
            command.env(name, value);
        }
    }

    let mut child = command.stderr(Stdio::piped()).spawn().unwrap();
    let stderr = Stderr::capture(&mut child);

    assert!(
        wait_until(
            || stderr.port(program).is_some() || child.try_wait().unwrap().is_some(),
            10
        ),
        "{program} neither listened nor exited"
    );
    let port = stderr.port(program).unwrap_or_default();

    (child, port, stderr)
}

/// A served child process and the directories to delete with it.
pub struct Served {
    pub child: Child,
    dirs: [PathBuf; 2],
}

impl Served {
    /// Takes over `child` and the two directories removed when it is dropped.
    pub fn new(child: Child, dirs: [PathBuf; 2]) -> Self {
        Self { child, dirs }
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        // A server a test already reaped must not be signalled again.
        if let Ok(None) = self.child.try_wait() {
            let _ = kill(Pid::from_raw(self.child.id() as i32), Signal::SIGTERM);

            let _ = self.child.wait();
        }

        for dir in &self.dirs {
            let _ = fs::remove_dir_all(dir);
        }
    }
}
