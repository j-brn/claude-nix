//! The `prompt` subcommand, which asks one question inside the prompt session.

use std::ffi::OsString;
use std::io::{self, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, process, str};

use host_service::window_size;
use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::termios::{FlushArg, SetArg, tcflush, tcgetattr, tcsetattr};
use nix::unistd::{isatty, read};
use ratatui_core::buffer::Buffer;
use zeroize::{Zeroize, Zeroizing};

use super::input::{Act, Input, SETTLE_MS, View};
use super::paint::paint;
use super::tty::raw_mode;
use super::unlock_screen::ask_to_unlock;
use super::wire::{EXPIRED, Question, parse, read_frame, remaining};

pub(super) const PROMPT_ARG: &str = "prompt";
pub(super) const TICK_MS: u16 = 200;
pub(super) const CLOSE_WAIT_MS: u16 = 5000;
// Bracketed paste, and focus reports: tmux sends one when a popup over the prompt closes, and
// the input disarms on it.
pub(super) const REPORTS_ON: &[u8] = b"\x1b[?2004h\x1b[?1004h";
pub(super) const REPORTS_OFF: &[u8] = b"\x1b[?1004l\x1b[?2004l";

/// Runs the `prompt <socket>` subcommand of a host helper in its tmux session and exits when
/// the arguments are exactly that, else returns: connects to `socket`, reads the question,
/// asks it on the terminal on stdin and stdout and writes the answer back, exiting 0 once an
/// answer was sent and 1 otherwise. Called first in `main`, before any argument parsing.
///
/// The process must not have started another thread: a question that unlocks the vault forks, and
/// the child would wait for ever on a lock that such a thread held.
pub fn prompt_subcommand() {
    let argv: Vec<OsString> = env::args_os().collect();

    if let [_, command, socket] = &argv[..]
        && command == PROMPT_ARG
    {
        process::exit(prompt_program(Path::new(socket)));
    }
}

pub(super) fn prompt_program(socket: &Path) -> i32 {
    let stdin = io::stdin();
    let stdout = io::stdout();

    if !isatty(&stdin).unwrap_or(false) || !isatty(&stdout).unwrap_or(false) {
        return 1;
    }

    let Ok(mut stream) = UnixStream::connect(socket) else {
        return 1;
    };
    let Some(payload) = read_frame(&mut stream) else {
        return 1;
    };
    let Ok(payload) = str::from_utf8(&payload) else {
        return 1;
    };
    let Some(question) = parse(payload) else {
        return 1;
    };
    let Ok(saved) = tcgetattr(&stdin) else {
        return 1;
    };

    if tcsetattr(&stdin, SetArg::TCSANOW, &raw_mode(&saved)).is_err() {
        return 1;
    }

    let mut out = stdout.lock();

    if question.unlock.is_some() {
        let sent = tcflush(&stdin, FlushArg::TCIFLUSH).is_ok()
            && ask_to_unlock(&question, stdin.as_fd(), &stream, &mut out);
        // A failure is ignored: the terminal may be gone, and this session ends with it.
        let _ = tcsetattr(&stdin, SetArg::TCSANOW, &saved);

        return i32::from(!sent);
    }

    let reply = tcflush(&stdin, FlushArg::TCIFLUSH)
        .ok()
        .and_then(|()| ask(&question, stdin.as_fd(), &stream, &mut out));
    let sent =
        reply.is_some_and(|reply| (&stream).write_all(format!("{reply}\n").as_bytes()).is_ok());

    // Exiting would end this session while the client may still show it; the helper goes first.
    if sent {
        let _ = out.write_all(b"\x1b[0m\x1b[H\x1b[2JAnswer sent.");
        let _ = out.flush();
        let _ = poll(
            &mut [PollFd::new(stream.as_fd(), PollFlags::POLLIN)],
            PollTimeout::from(CLOSE_WAIT_MS),
        );
    }

    let _ = out.write_all(b"\x1b[0m\x1b[H\x1b[2J");
    let _ = out.flush();
    let _ = tcsetattr(&stdin, SetArg::TCSANOW, &saved);

    if sent { 0 } else { 1 }
}

fn ask(
    question: &Question,
    tty: BorrowedFd,
    stream: &UnixStream,
    out: &mut impl Write,
) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(question.timeout.into());
    let reply = out
        .write_all(REPORTS_ON)
        .ok()
        .and_then(|()| converse(question, deadline, tty, stream, out));
    // A failure is ignored: the terminal may be gone.
    let _ = out.write_all(REPORTS_OFF);

    reply
}

#[expect(
    clippy::too_many_lines,
    reason = "one event loop over local state that a split would pass around as a struct"
)]
pub(super) fn converse(
    question: &Question,
    deadline: Instant,
    tty: BorrowedFd,
    stream: &UnixStream,
    out: &mut impl Write,
) -> Option<String> {
    let mut checked = vec![true; question.rows.len()];
    let mut input = Input::new(Instant::now());
    let mut size = window_size(tty);
    let mut chunk = Zeroizing::new([0; 256]);
    let mut shown: Option<Buffer> = None;
    let mut at = question.rows.len();
    let mut fits = false;
    let mut view = View::UNSEEN;
    // Not in `view`, which the session screen replaces.
    let mut top = 0;
    let mut idle = false;

    loop {
        let Some(left) = remaining(deadline) else {
            return Some(EXPIRED.to_string());
        };
        let now = Instant::now();
        let current = window_size(tty);

        if current != size {
            size = current;
            top = 0;
            shown = None;
            input.disarm(now);
        }

        // `at`, `fits` and `view` are still those of the frame on screen.
        match input
            .tick(now, idle)
            .and_then(|key| question.act(key, at, fits, view))
        {
            Some(Act::Move(to)) => at = to,
            Some(Act::Scroll(to)) => top = to,
            Some(Act::Show(next)) => {
                // Back on the prompt, the quiet second starts again once that frame is out.
                if matches!(next, View::Prompt { .. }) {
                    input.disarm(now);
                    shown = None;
                }

                view = next;
            }
            Some(Act::Disarm) => input.disarm(now),
            Some(Act::Toggle(row)) => checked[row] = !checked[row],
            Some(Act::Done) => {
                return Some(
                    "pick ".to_string()
                        + &checked
                            .iter()
                            .map(|&on| if on { '1' } else { '0' })
                            .collect::<String>(),
                );
            }
            Some(Act::Reply(reply)) => return Some(reply.to_string()),
            None => {}
        }

        let locked = !question.answers(fits, view);
        let frame;

        (frame, fits, view) = match view {
            View::Prompt { .. } => question.render(&checked, at, top, input.armed, left, size),
            View::Screen { top, .. } => question.screen(top, input.armed, left, size),
        };

        if let View::Prompt { top: drawn, .. } = view {
            top = drawn;
        }

        let unlocked = locked && question.answers(fits, view);

        if shown.as_ref() != Some(&frame) {
            out.write_all(paint(&frame).as_bytes()).ok()?;
            out.flush().ok()?;

            // An Enter typed behind the key that scrolled to the end must not answer.
            if shown.is_none() || unlocked {
                input.disarm(Instant::now());
            }

            shown = Some(frame);
        }

        let mut fds = [
            PollFd::new(tty, PollFlags::POLLIN),
            PollFd::new(stream.as_fd(), PollFlags::POLLIN),
        ];
        let wait = if input.held.is_some() {
            SETTLE_MS
        } else {
            TICK_MS
        };

        idle = match poll(&mut fds, PollTimeout::from(wait)) {
            Ok(ready) => ready == 0,
            Err(Errno::EINTR) => false,
            Err(_) => return None,
        };

        // The helper writes nothing after the question, so anything readable is its end closing.
        if fds[1].revents() != Some(PollFlags::empty()) {
            return None;
        }

        let ready = fds[0].revents()?;

        if !ready.contains(PollFlags::POLLIN) {
            if ready.is_empty() {
                continue;
            }

            return None;
        }

        let n = read(tty, &mut *chunk).ok().filter(|&n| n > 0)?;

        input.feed(&chunk[..n], Instant::now());
        chunk.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use std::os::fd::{AsFd, AsRawFd};
    use std::sync::Mutex;
    use std::thread;

    use nix::pty::{Winsize, openpty};

    use super::*;
    use crate::terminal::fixture::{numbered, question};

    fn assert_reports_end(out: &str) {
        for mode in ["1004", "2004"] {
            let on = out.rfind(&format!("\x1b[?{mode}h")).unwrap();
            let off = out.rfind(&format!("\x1b[?{mode}l")).unwrap();

            assert!(off > on, "{mode}");
        }
    }

    enum Step<'a> {
        Type(&'a [u8]),
        Resize(u16, u16),
        Await(&'a str),
    }

    struct Shared<'a>(&'a Mutex<Vec<u8>>);

    impl Write for Shared<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn window(cols: u16, rows: u16) -> Winsize {
        Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        }
    }

    fn converse_on_a_pty(typed: &[(u64, &[u8])]) -> (Option<String>, Duration, String) {
        let q = Question {
            timeout: 3,
            context: "session text",
            ..question(false, "", "run?")
        };
        let steps: Vec<_> = typed
            .iter()
            .map(|&(after, keys)| (after, Step::Type(keys)))
            .collect();

        converse_about(&q, &steps)
    }

    // A question of 30 rows, which takes two pages down at 80x24.
    fn converse_scrolling(steps: &[(u64, Step)]) -> (Option<String>, String) {
        let text = numbered(30);
        let q = Question {
            timeout: 6,
            context: "session text",
            ..question(false, "", &text)
        };
        let (reply, _, out) = converse_about(&q, steps);

        (reply, out)
    }

    fn converse_about(q: &Question, steps: &[(u64, Step)]) -> (Option<String>, Duration, String) {
        let pty = openpty(&window(80, 24), None).unwrap();
        let saved = tcgetattr(&pty.slave).unwrap();

        tcsetattr(&pty.slave, SetArg::TCSANOW, &raw_mode(&saved)).unwrap();

        // A closed peer ends the conversation, so the helper's end stays open throughout.
        let (stream, _helper) = UnixStream::pair().unwrap();
        let start = Instant::now();
        let out = Mutex::new(Vec::new());

        thread::scope(|s| {
            let prompt = s.spawn(|| {
                let reply = ask(q, pty.slave.as_fd(), &stream, &mut Shared(&out));
                let took = start.elapsed();
                let out = String::from_utf8(out.lock().unwrap().clone()).unwrap();

                (reply, took, out)
            });

            for (after, step) in steps {
                thread::sleep(Duration::from_millis(*after));

                match *step {
                    Step::Type(keys) => {
                        assert_eq!(nix::unistd::write(&pty.master, keys), Ok(keys.len()));
                    }
                    Step::Resize(cols, rows) => {
                        let size = window(cols, rows);

                        // SAFETY: TIOCSWINSZ only reads the winsize it is given.
                        let done =
                            unsafe { libc::ioctl(pty.master.as_raw_fd(), libc::TIOCSWINSZ, &size) };

                        assert_eq!(done, 0);
                    }
                    Step::Await(text) => {
                        while !String::from_utf8_lossy(&out.lock().unwrap()).contains(text) {
                            assert!(!prompt.is_finished(), "never shown: {text}");
                            thread::sleep(Duration::from_millis(10));
                        }
                    }
                }
            }

            let result = prompt.join().unwrap();

            assert_reports_end(&result.2);

            result
        })
    }

    #[test]
    fn converse_takes_enter_after_a_quiet_second() {
        assert_eq!(
            converse_on_a_pty(&[(1500, b"\r")]).0.as_deref(),
            Some("allow")
        );
    }

    #[test]
    fn converse_drops_enter_right_after_the_session_screen() {
        let (reply, took, out) = converse_on_a_pty(&[(1500, b"\t"), (300, b"\t"), (200, b"\r")]);
        let screen = out
            .rfind("Session screen when this prompt was shown")
            .unwrap();

        assert_eq!(reply.as_deref(), Some(EXPIRED));
        assert!(took >= Duration::from_secs(3));
        assert!(out.rfind("> Allow").unwrap() > screen);
    }

    #[test]
    fn converse_drops_enter_right_after_a_focus_report() {
        for report in [b"\x1b[I", b"\x1b[O"] {
            let (reply, took, _) = converse_on_a_pty(&[(1500, report), (200, b"\r")]);

            assert_eq!(reply.as_deref(), Some(EXPIRED));
            assert!(took >= Duration::from_secs(3));
        }
    }

    #[test]
    fn ask_ends_the_reports_when_the_helper_is_gone() {
        let pty = openpty(None, None).unwrap();
        let (stream, helper) = UnixStream::pair().unwrap();
        let mut out = Vec::new();

        drop(helper);

        let reply = ask(
            &question(false, "", "run?"),
            pty.slave.as_fd(),
            &stream,
            &mut out,
        );

        assert_eq!(reply, None);
        assert_reports_end(str::from_utf8(&out).unwrap());
    }

    const PAGE_DOWN: Step = Step::Type(b"\x1b[6~");
    const ENTER: Step = Step::Type(b"\r");
    const TAB: Step = Step::Type(b"\t");
    const END: &str = "-30 of 30.";

    fn last_frame(out: &str) -> &str {
        out.rsplit("\x1b[2J").next().unwrap()
    }

    #[test]
    fn converse_drops_enter_before_the_last_row_is_shown() {
        for steps in [&[(1300, ENTER)][..], &[(1300, PAGE_DOWN), (1300, ENTER)]] {
            let (reply, out) = converse_scrolling(steps);

            assert_eq!(reply.as_deref(), Some(EXPIRED));
            assert!(last_frame(&out).contains("Scroll to the end to answer."));
        }
    }

    #[test]
    fn converse_takes_enter_after_a_quiet_second_at_the_end() {
        let (reply, out) =
            converse_scrolling(&[(1300, PAGE_DOWN), (300, PAGE_DOWN), (1500, ENTER)]);

        assert_eq!(reply.as_deref(), Some("allow"));
        assert!(last_frame(&out).contains(END));
    }

    #[test]
    fn converse_drops_enter_right_behind_the_key_that_reaches_the_end() {
        let (reply, out) = converse_scrolling(&[
            (1300, PAGE_DOWN),
            (300, PAGE_DOWN),
            (0, Step::Await(END)),
            (0, ENTER),
        ]);

        assert_eq!(reply.as_deref(), Some(EXPIRED));
        assert!(last_frame(&out).contains(END));
    }

    #[test]
    fn converse_starts_at_the_top_after_a_resize() {
        let (reply, out) = converse_scrolling(&[
            (1300, PAGE_DOWN),
            (300, PAGE_DOWN),
            (300, Step::Resize(90, 24)),
            (1600, ENTER),
        ]);

        assert_eq!(reply.as_deref(), Some(EXPIRED));
        assert!(out.contains(END));
        assert!(last_frame(&out).contains("Rows 1-"));
    }

    #[test]
    fn converse_keeps_the_end_but_drops_enter_right_after_the_session_screen() {
        let (reply, out) = converse_scrolling(&[
            (1300, PAGE_DOWN),
            (300, PAGE_DOWN),
            (1500, TAB),
            (300, TAB),
            (200, ENTER),
        ]);
        let screen = out.rfind("Session screen when").unwrap();

        assert_eq!(reply.as_deref(), Some(EXPIRED));
        assert!(out.rfind("> Allow").unwrap() > screen);
        assert!(last_frame(&out).contains(END));
    }

    #[test]
    fn converse_starts_at_the_top_after_a_resize_on_the_session_screen() {
        let (_, out) = converse_scrolling(&[
            (1300, PAGE_DOWN),
            (300, TAB),
            (300, Step::Resize(90, 24)),
            (1600, TAB),
        ]);
        let screen = out.rfind("Session screen when").unwrap();

        assert!(!out[..screen].contains(END));
        assert!(out[..screen].contains("Rows 15-"));
        assert!(last_frame(&out).contains("Rows 1-"));
    }
}
