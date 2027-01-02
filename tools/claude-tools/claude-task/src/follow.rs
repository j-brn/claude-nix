//! The log of a job, followed on the terminal.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsFd;
use std::path::Path;
use std::time::{Duration, Instant};

use host_service::job::{LOG, State, clean, dir, last_lines};
use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::termios::{LocalFlags, SetArg, tcgetattr, tcsetattr};
use nix::unistd::read;

use crate::jobs::Job;
use crate::tmux::drain_input;

const FIRST_LINES: usize = 40;
const CHUNK: usize = 64 * 1024;
const WAIT_MS: u16 = 250;
const ASK_INTERVAL: Duration = Duration::from_secs(2);
const CTRL_C: u8 = 3;
const CLEAR_LINE: &str = "\r\x1b[K";

/// Shows the log of `job` from its last lines on until the job has ended or Ctrl-C is typed on
/// stdin, a terminal. Whatever else is typed is dropped. Returns how the job ended, or `None`
/// after Ctrl-C.
///
/// # Errors
///
/// Fails when the log or the terminal cannot be read.
pub(crate) fn follow(home: &Path, systemctl: &Path, job: &Job) -> io::Result<Option<State>> {
    let log = host_service::open_regular(&dir(home, &job.record.id).join(LOG))?;
    let stdin = io::stdin();
    let saved = tcgetattr(&stdin)?;
    let mut keys = saved.clone();

    // Ctrl-C arrives as a byte, so it cannot end this program.
    keys.local_flags
        .remove(LocalFlags::ICANON | LocalFlags::ECHO | LocalFlags::ISIG | LocalFlags::IEXTEN);
    tcsetattr(&stdin, SetArg::TCSANOW, &keys)?;

    let ended = show(log, systemctl, job);
    let drained = drain_input();

    tcsetattr(&stdin, SetArg::TCSAFLUSH, &saved)?;
    drained?;
    ended
}

fn show(mut log: File, systemctl: &Path, job: &Job) -> io::Result<Option<State>> {
    let start = log.metadata()?.len().saturating_sub(CHUNK as u64);
    let mut chunk = Vec::with_capacity(CHUNK);
    let mut line = LastLine::default();
    let mut asked: Option<Instant> = None;
    let mut ended = None;

    log.seek(SeekFrom::Start(start))?;
    Read::by_ref(&mut log)
        .take(CHUNK as u64)
        .read_to_end(&mut chunk)?;
    write(&line.add(last_lines(&chunk, FIRST_LINES), width()))?;

    loop {
        // A command can empty its log, for example with `> /dev/stdout`.
        if log.metadata()?.len() < log.stream_position()? {
            write(&line.end())?;
            line = LastLine::default();
            log.rewind()?;
        }

        chunk.clear();
        Read::by_ref(&mut log)
            .take(CHUNK as u64)
            .read_to_end(&mut chunk)?;

        let quiet = chunk.is_empty();

        if !quiet {
            write(&line.add(&chunk, width()))?;
        } else if ended.is_some() {
            break;
        } else if asked.is_none_or(|asked| asked.elapsed() >= ASK_INTERVAL) {
            // An unanswered question is no end of the job.
            ended = job.end(systemctl).unwrap_or_default();
            asked = Some(Instant::now());

            // Read once more, since the job may have written until its end.
            if ended.is_some() {
                continue;
            }
        }

        if interrupted(if quiet { WAIT_MS } else { 0 })? {
            ended = None;
            break;
        }
    }

    write(&line.end())?;

    Ok(ended)
}

fn write(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();

    out.write_all(text.as_bytes())?;
    out.flush()
}

// The columns a line can fill without the cursor leaving its row.
fn width() -> usize {
    let (columns, _) = host_service::window_size(io::stdout().as_fd());

    usize::from(columns).checked_sub(1).unwrap_or(usize::MAX)
}

// Waits up to `timeout` milliseconds for input and returns whether it holds a Ctrl-C or has ended.
fn interrupted(timeout: u16) -> io::Result<bool> {
    let stdin = io::stdin();
    let mut fds = [PollFd::new(stdin.as_fd(), PollFlags::POLLIN)];

    match poll(&mut fds, PollTimeout::from(timeout)) {
        Ok(0) | Err(Errno::EINTR) => return Ok(false),
        ready => ready?,
    };

    let mut keys = [0; 1024];
    // Not through the buffer of `Stdin`, where `poll` would not see what is left.
    let count = read(&stdin, &mut keys)?;

    Ok(count == 0 || keys[..count].contains(&CTRL_C))
}

/// The last line of a log while it has no line break, as far as its newest version needs it.
#[derive(Default)]
struct LastLine(Vec<u8>);

impl LastLine {
    /// What replaces the last line on a terminal when `new` was written to the log. The new last
    /// line is cut to `width` until it is complete, since only one row can be replaced.
    fn add(&mut self, new: &[u8], width: usize) -> String {
        let mut text = String::from(CLEAR_LINE);

        self.0.extend(new);

        if let Some(end) = self.0.iter().rposition(|&b| b == b'\n') {
            let rest = self.0.split_off(end + 1);

            text += &clean(&self.0);
            self.0 = rest;
        }

        let last = clean(&self.0);

        // A log without line breaks must not fill the memory.
        if last.len() > CHUNK {
            self.0.clear();
            return text + &last + "\n";
        }

        text.extend(last.replace('\t', " ").chars().take(width));

        // The next bytes tell whether a `\r` at the end rewrites the line or ends it.
        let returned = self.0.ends_with(b"\r");

        self.0 = last.into_bytes();
        self.0.extend(returned.then_some(b'\r'));

        text
    }

    /// Completes a last line that has no line break.
    fn end(&self) -> String {
        if self.0.is_empty() {
            String::new()
        } else {
            format!("{CLEAR_LINE}{}\n", clean(&self.0))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows a terminal shows after `text`, each cleared where [`CLEAR_LINE`] says so.
    fn rows(text: &str) -> Vec<String> {
        text.split('\n')
            .map(|row| row.rsplit(CLEAR_LINE).next().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_log_shows_the_same_however_its_bytes_arrive() {
        let log = b"a\n10%\r20%\r30%\r\nb\tc\n\n\x1b[2J\xc3\xa9\r1\r22\r\rlast";
        let expected = ["a", "30%", "b\tc", "", "last", ""];

        for size in 1..=log.len() {
            let mut line = LastLine::default();
            let mut shown: String = log.chunks(size).map(|new| line.add(new, 80)).collect();

            shown += &line.end();
            assert_eq!(rows(&shown), expected, "{size}");
        }
    }

    #[test]
    fn the_last_line_is_cut_until_it_is_complete() {
        let mut line = LastLine::default();

        assert_eq!(line.add(b"x\n\tabcdef", 4), "\r\x1b[Kx\n abc");
        assert_eq!(line.add(b"g", 4), "\r\x1b[K abc");
        assert_eq!(line.end(), "\r\x1b[K\tabcdefg\n");
        assert_eq!(line.add(b"\n", 4), "\r\x1b[K\tabcdefg\n");
        assert_eq!(line.end(), "");
    }

    #[test]
    fn a_line_that_is_rewritten_or_never_ends_stays_small() {
        let mut line = LastLine::default();

        for _ in 0..1000 {
            line.add(b"\r 50% of the epoch", 80);
        }
        assert_eq!(line.0, b" 50% of the epoch");

        let shown = line.add(&[b'x'; CHUNK], 80);

        assert!(shown.ends_with("xx\n") && line.0.is_empty());
    }
}
