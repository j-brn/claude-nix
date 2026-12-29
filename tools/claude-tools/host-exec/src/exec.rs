//! Running an approved command and streaming its output to the client.

use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::process::Child;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use std::{fs, io, mem, thread};

use host_service::{EXIT, STDERR, STDOUT, json_string, spawn};
use nix::sys::signal::{Signal, killpg};
use nix::sys::wait::waitpid;
use nix::unistd::Pid;

use crate::broker::{Broker, frame};
use crate::unlock::Pipe;

pub(crate) static RUNNING: Mutex<Vec<i32>> = Mutex::new(Vec::new());

impl Broker {
    pub(crate) fn stream(
        &'static self,
        conn: Arc<UnixStream>,
        mut child: Child,
        cmd: String,
        pipe: Option<Pipe>,
    ) {
        let pid = child.id() as i32;
        let sender = Arc::new(Sender {
            conn: Arc::clone(&conn),
            done: Mutex::new(false),
        });
        let (finished, readers) = mpsc::channel();
        let (exited, reapable) = mpsc::channel::<()>();
        let watcher = Arc::clone(&sender);
        let watched = cmd.clone();
        let leftover = pipe.clone();

        RUNNING
            .lock()
            .expect("no thread panics while holding RUNNING")
            .push(pid);

        // Only the watcher signals and reaps: until the reap, the zombie keeps the
        // pid and group id from reuse, so no signal reaches a recycled group.
        let watch = spawn(move || self.watch(conn, pid, watcher, watched, reapable, leftover));

        if let Err(e) = watch {
            self.note("error", &format!("thread: {e} cmd={}", json_string(&cmd)));
            signal_group(pid, Signal::SIGKILL);
            drop(child);
            reap(pid);
            return;
        }

        let pumped = [
            child
                .stdout
                .take()
                .map(|pipe| pump(pipe, STDOUT, Arc::clone(&sender), finished.clone())),
            child
                .stderr
                .take()
                .map(|pipe| pump(pipe, STDERR, Arc::clone(&sender), finished.clone())),
        ];

        // A pipe nobody reads only makes the command's writes to it fail.
        for result in pumped.into_iter().flatten() {
            if let Err(e) = result {
                self.note("error", &format!("thread: {e} cmd={}", json_string(&cmd)));
            }
        }

        drop(finished);
        let status = exit_code(pid);

        drop(exited);
        drop(pipe);
        // A background child or a root process under sudo can hold the pipes
        // open for good; the reply follows the main process, not the pipes.
        let deadline = Instant::now() + Duration::from_secs(2);

        for _ in 0..2 {
            if readers
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .is_err()
            {
                break;
            }
        }

        if let Ok(code) = status {
            self.note("exit", &format!("{code} cmd={}", json_string(&cmd)));
            sender.send(EXIT, &code.to_be_bytes());
        }

        // Wakes the watcher, so the rest of the group stops now, not when the client hangs up.
        let _ = sender.conn.shutdown(Shutdown::Both);
    }

    fn watch(
        &self,
        conn: Arc<UnixStream>,
        pid: i32,
        watcher: Arc<Sender>,
        watched: String,
        reapable: mpsc::Receiver<()>,
        leftover: Option<Pipe>,
    ) {
        // Returns on any byte, EOF or error; the handler shuts the socket down after the reply.
        let _ = (&*conn).read(&mut [0; 1]);
        // Frees a pump blocked writing to a client that stopped reading,
        // which holds the done lock taken below.
        let _ = conn.shutdown(Shutdown::Both);
        let signalled = signal_group(pid, Signal::SIGTERM);

        if !watcher.is_done() {
            self.note("killed", &format!("cmd={}", json_string(&watched)));
        }

        if signalled {
            stop(pid);
        }

        let _ = reapable.recv();

        reap(pid);
        drop(leftover);
    }
}

struct Sender {
    conn: Arc<UnixStream>,
    done: Mutex<bool>,
}

impl Sender {
    fn send(&self, tag: u8, payload: &[u8]) {
        let mut done = self.done.lock().expect("no thread panics while sending");

        if *done {
            return;
        }

        *done = tag == EXIT;

        if (&*self.conn).write_all(&frame(tag, payload)).is_err() {
            let _ = self.conn.shutdown(Shutdown::Both);
        }
    }

    fn is_done(&self) -> bool {
        *self.done.lock().expect("no thread panics while sending")
    }
}

fn pump(
    mut pipe: impl Read + Send + 'static,
    tag: u8,
    sender: Arc<Sender>,
    finished: mpsc::Sender<()>,
) -> io::Result<()> {
    spawn(move || {
        let mut buf = vec![0; 65536];

        loop {
            match pipe.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => sender.send(tag, &buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }

        let _ = finished.send(());
    })
}

// Raw libc: nix's waitid fails on deaths by real-time signals, which have no
// `Signal` variant, and the reply would lose its exit code.
fn exit_code(pid: i32) -> io::Result<i32> {
    // SAFETY: siginfo_t is plain data, for which all zeroes is a valid value.
    let mut info: libc::siginfo_t = unsafe { mem::zeroed() };
    // SAFETY: waitid writes only into `info`, which outlives the call.
    let waited = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOWAIT,
        )
    };

    if waited != 0 {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: waitid succeeded for an exited child, so si_status is set.
    let status = unsafe { info.si_status() };

    Ok(if info.si_code == libc::CLD_EXITED {
        status
    } else {
        128 + status
    })
}

fn reap(pid: i32) {
    RUNNING
        .lock()
        .expect("no thread panics while holding RUNNING")
        .retain(|&running| running != pid);
    // nix reaps the child but returns EINVAL when decoding a real-time-signal
    // death; `exit_code` reads the status.
    let _ = waitpid(Pid::from_raw(pid), None);
}

// SIGKILL follows even when /proc shows no running member: /proc can miss live
// threads under an exited leader, and the zombie keeps the group from reuse.
fn stop(pgid: i32) {
    let deadline = Instant::now() + Duration::from_secs(10);

    while group_alive(pgid) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(100));
    }

    signal_group(pgid, Signal::SIGKILL);
}

// Zombies still count for killpg, so only /proc tells whether a member runs.
// Without /proc the group counts as alive and gets the full wait.
fn group_alive(pgid: i32) -> bool {
    let Ok(entries) = fs::read_dir("/proc") else {
        return true;
    };
    let pgid = pgid.to_string();

    entries.flatten().any(|entry| {
        let stat = fs::read(entry.path().join("stat")).unwrap_or_default();
        // The command name can hold ") ", so the fields start after the last one.
        let fields: Vec<&[u8]> = stat
            .windows(2)
            .rposition(|pair| pair == b") ")
            .map_or_else(Vec::new, |end| stat[end + 2..].split(|&b| b == b' ').collect());

        matches!(fields.as_slice(), [state, _, group, ..] if *group == pgid.as_bytes() && !matches!(*state, b"Z" | b"X"))
    })
}

pub(crate) fn signal_group(pgid: i32, signal: Signal) -> bool {
    killpg(Pid::from_raw(pgid), signal).is_ok()
}
