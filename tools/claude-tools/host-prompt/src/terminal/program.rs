//! The `prompt` subcommand, which asks one question inside the prompt session.

use std::ffi::OsString;
use std::io::{self, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, process, str};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::termios::{FlushArg, SetArg, tcflush, tcgetattr, tcsetattr};
use nix::unistd::{isatty, read};
use ratatui_core::buffer::Buffer;

use super::input::{Act, Input, SETTLE_MS, View};
use super::render::paint;
use super::tty::{raw_mode, window_size};
use super::wire::{EXPIRED, Question, parse, read_frame, remaining};

pub(super) const PROMPT_ARG: &str = "prompt";
const TICK_MS: u16 = 200;
const CLOSE_WAIT_MS: u16 = 5000;
// Bracketed paste, and focus reports: tmux sends one when a popup over the prompt closes, and
// the input disarms on it.
const REPORTS_ON: &[u8] = b"\x1b[?2004h\x1b[?1004h";
const REPORTS_OFF: &[u8] = b"\x1b[?1004l\x1b[?2004l";

/// Runs the `prompt <socket>` subcommand of a host helper in its tmux session and exits when
/// the arguments are exactly that, else returns: connects to `socket`, reads the question,
/// asks it on the terminal on stdin and stdout and writes the answer back, exiting 0 once an
/// answer was sent and 1 otherwise. Called first in `main`, before any argument parsing.
pub fn prompt_subcommand() {
    let argv: Vec<OsString> = env::args_os().collect();

    if let [_, command, socket] = &argv[..]
        && command == PROMPT_ARG
    {
        process::exit(prompt_program(Path::new(socket)));
    }
}

fn prompt_program(socket: &Path) -> i32 {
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
    let reply = out
        .write_all(REPORTS_ON)
        .ok()
        .and_then(|()| converse(question, tty, stream, out));
    let _ = out.write_all(REPORTS_OFF);

    reply
}

#[expect(
    clippy::too_many_lines,
    reason = "one event loop over local state that a split would pass around as a struct"
)]
fn converse(
    question: &Question,
    tty: BorrowedFd,
    stream: &UnixStream,
    out: &mut impl Write,
) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(question.timeout.into());
    let mut checked = vec![true; question.rows.len()];
    let mut input = Input::new(Instant::now());
    let mut size = window_size(tty);
    let mut chunk = [0; 256];
    let mut shown: Option<Buffer> = None;
    let mut at = question.rows.len();
    let mut fits = false;
    let mut view = View::Prompt;
    let mut idle = false;

    loop {
        let Some(left) = remaining(deadline) else {
            return Some(EXPIRED.to_string());
        };
        let now = Instant::now();
        let current = window_size(tty);

        if current != size {
            size = current;
            input.disarm(now);
        }

        // `at`, `fits` and `view` are still those of the frame on screen.
        match input
            .tick(now, idle)
            .and_then(|key| question.act(key, at, fits, view))
        {
            Some(Act::Move(to)) => at = to,
            Some(Act::Show(next)) => {
                // Back on the prompt, the quiet second starts again once that frame is out.
                if next == View::Prompt {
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

        let frame;

        (frame, fits, view) = match view {
            View::Prompt => {
                let (frame, fits) = question.render(&checked, at, input.armed, left, size);

                (frame, fits, view)
            }
            View::Screen { top, .. } => question.screen(top, input.armed, left, size),
        };

        if shown.as_ref() != Some(&frame) {
            out.write_all(paint(&frame).as_bytes()).ok()?;
            out.flush().ok()?;

            if shown.is_none() {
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

        let n = read(tty, &mut chunk).ok().filter(|&n| n > 0)?;

        input.feed(&chunk[..n], Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsFd;
    use std::thread;

    use nix::pty::{Winsize, openpty};

    use super::*;
    use crate::terminal::fixture::question;

    fn assert_reports_end(out: &str) {
        for mode in ["1004", "2004"] {
            let on = out.rfind(&format!("\x1b[?{mode}h")).unwrap();
            let off = out.rfind(&format!("\x1b[?{mode}l")).unwrap();

            assert!(off > on, "{mode}");
        }
    }

    fn converse_on_a_pty(typed: &[(u64, &[u8])]) -> (Option<String>, Duration, String) {
        let window = Winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let pty = openpty(&window, None).unwrap();
        let saved = tcgetattr(&pty.slave).unwrap();

        tcsetattr(&pty.slave, SetArg::TCSANOW, &raw_mode(&saved)).unwrap();

        // A closed peer ends the conversation, so the helper's end stays open throughout.
        let (stream, _helper) = UnixStream::pair().unwrap();
        let q = Question {
            timeout: 3,
            context: "session text",
            ..question(false, "", "run?")
        };
        let start = Instant::now();

        thread::scope(|s| {
            let prompt = s.spawn(|| {
                let mut out = Vec::new();
                let reply = ask(&q, pty.slave.as_fd(), &stream, &mut out);

                (reply, start.elapsed(), String::from_utf8(out).unwrap())
            });

            for (after, key) in typed {
                thread::sleep(Duration::from_millis(*after));
                assert_eq!(nix::unistd::write(&pty.master, key), Ok(key.len()));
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
}
