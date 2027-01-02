//! The popup's terminal in raw mode.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::termios::{SetArg, Termios, cfmakeraw, tcgetattr, tcsetattr};

use super::keys::{Key, Keys};

/// How long the rest of an escape sequence may take, in milliseconds.
const SETTLE: u16 = 50;
/// How often the size is looked at, in milliseconds.
const TICK: u16 = 250;

pub(super) enum Event {
    Key(Key),
    Resized,
    /// The terminal is gone or the program has to end.
    End,
}

/// A terminal that is restored on drop.
pub(super) struct Terminal {
    tty: File,
    saved: Termios,
    signals: UnixStream,
    keys: Keys,
}

impl Terminal {
    /// Takes over the terminal `tty` and drops what was typed before.
    pub(super) fn open(tty: BorrowedFd) -> io::Result<Self> {
        let saved = tcgetattr(tty)?;
        let mut raw = saved.clone();
        let mut terminal = Self {
            tty: tty.try_clone_to_owned()?.into(),
            saved,
            signals: host_service::shutdown_signals()?,
            keys: Keys::default(),
        };

        cfmakeraw(&mut raw);
        tcsetattr(tty, SetArg::TCSAFLUSH, &raw)?;
        // The alternate screen, without a cursor and without wrapping.
        terminal.tty.write_all(b"\x1b[?1049h\x1b[?25l\x1b[?7l")?;

        Ok(terminal)
    }

    /// The columns and rows.
    pub(super) fn size(&self) -> (usize, usize) {
        let (columns, rows) = host_service::window_size(self.tty.as_fd());

        (columns.into(), rows.into())
    }

    /// Draws `rows` on a screen with `lines` lines.
    pub(super) fn show(&mut self, lines: usize, rows: &[String]) -> io::Result<()> {
        let mut out = String::new();

        for at in 0..lines {
            let row = rows.get(at).map_or("", String::as_str);

            // Cleared first: after a row of full width the cursor is still on its last cell.
            write!(out, "\x1b[{};1H\x1b[2K{row}\x1b[0m", at + 1).map_err(io::Error::other)?;
        }

        self.tty.write_all(out.as_bytes())
    }

    /// Waits for a key or for another size than `size`.
    pub(super) fn event(&mut self, size: (usize, usize)) -> io::Result<Event> {
        loop {
            if let Some(key) = self.keys.next() {
                return Ok(Event::Key(key));
            }
            if self.size() != size {
                return Ok(Event::Resized);
            }

            let wait = if self.keys.is_partial() { SETTLE } else { TICK };
            let mut fds = [
                PollFd::new(self.tty.as_fd(), PollFlags::POLLIN),
                PollFd::new(self.signals.as_fd(), PollFlags::POLLIN),
            ];

            match poll(&mut fds, PollTimeout::from(wait)) {
                Err(Errno::EINTR) => continue,
                result => result?,
            };

            let [typed, ended] = fds.map(|fd| fd.any().unwrap_or(true));

            if ended {
                return Ok(Event::End);
            }

            if typed {
                let mut bytes = [0; 256];
                let length = self.tty.read(&mut bytes)?;

                if length == 0 {
                    return Ok(Event::End);
                }

                self.keys.feed(&bytes[..length]);
            } else if let Some(key) = self.keys.settle() {
                return Ok(Event::Key(key));
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // Nothing is left to do about a terminal that cannot be restored.
        let _ = self.tty.write_all(b"\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l");
        let _ = tcsetattr(&self.tty, SetArg::TCSAFLUSH, &self.saved);
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use nix::pty::{OpenptyResult, openpty};
    use nix::sys::termios::LocalFlags;

    use super::*;

    fn is_raw(pty: &OpenptyResult) -> bool {
        !tcgetattr(&pty.slave)
            .unwrap()
            .local_flags
            .intersects(LocalFlags::ICANON | LocalFlags::ECHO)
    }

    #[test]
    fn a_panic_restores_the_terminal() {
        let pty = openpty(None, None).unwrap();
        let panicked = thread::scope(|scope| {
            scope
                .spawn(|| {
                    let _terminal = Terminal::open(pty.slave.as_fd()).unwrap();

                    assert!(!is_raw(&pty), "raw while open");
                })
                .join()
        });

        assert!(panicked.is_err());
        assert!(!is_raw(&pty));
    }

    #[test]
    fn event_gives_keys_a_new_size_and_the_end() {
        let pty = openpty(None, None).unwrap();
        let mut terminal = Terminal::open(pty.slave.as_fd()).unwrap();
        let mut master = File::from(pty.master);
        let size = terminal.size();

        master.write_all(b"j\x1b[").unwrap();
        assert!(matches!(
            terminal.event(size).unwrap(),
            Event::Key(Key::Down)
        ));
        master.write_all(b"6~\x1b").unwrap();
        assert!(matches!(
            terminal.event(size).unwrap(),
            Event::Key(Key::PageDown)
        ));
        assert!(matches!(
            terminal.event(size).unwrap(),
            Event::Key(Key::Close)
        ));
        assert!(matches!(terminal.event((1, 1)).unwrap(), Event::Resized));
        drop(master);
        assert!(!matches!(
            terminal.event(size),
            Ok(Event::Key(_) | Event::Resized)
        ));
    }
}
