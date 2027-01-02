//! The password field, the run of the unlock program behind it, and the end of their screen.
//!
//! The pane below may be one that a jail reads. So a key typed for the password must not reach it,
//! and the screen goes only once no more are to come. A crash of the process that converses is
//! covered by its parent, a kill of both is not: tmux then moves the client to another session.

use std::io::{self, PipeWriter, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::process;
use std::time::{Duration, Instant};

use host_service::window_size;
use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::termios::{FlushArg, tcflush};
use nix::unistd::read;
use ratatui_core::buffer::Buffer;
use zeroize::{Zeroize, Zeroizing};

use super::field::Field;
use super::input::{EscKey, QUIET, SETTLE_MS};
use super::paint::paint;
use super::program::{CLOSE_WAIT_MS, REPORTS_OFF, REPORTS_ON, TICK_MS, converse};
use super::unlock_frames::{DENIED, ENDED, FIELD_ENDED};
use super::wire::{DENY, EXPIRED, Question, STARTED, UNLOCK, UNLOCKED, remaining};
use crate::unlock::{UnlockExit, UnlockRun};

const ENDED_QUIET: Duration = Duration::from_secs(3);
// Longer, since the rest of a password may follow after a pause.
const FIELD_ENDED_QUIET: Duration = Duration::from_secs(60);
// What the shell gives a program it cannot start.
const NOT_STARTED: i32 = 127;
const RUNS: &[u8] = b"1";
const RUNS_NOT: &[u8] = b"0";

enum Event {
    Read(usize),
    Idle,
    // The request has ended, its time is over or the terminal is gone.
    Over,
}

enum Left {
    Replied(&'static str),
    // The choice comes back, with the status of the unlock program.
    Failed(i32),
    Ended,
}

struct Screen<'a, W> {
    question: &'a Question<'a>,
    deadline: Instant,
    tty: BorrowedFd<'a>,
    stream: &'a UnixStream,
    out: &'a mut W,
    shown: Option<Buffer>,
}

impl<W: Write> Screen<'_, W> {
    // What was typed before the field was there is no part of the password.
    fn password(&mut self, runs: &mut PipeWriter) -> Left {
        let mut field = Field::new(Instant::now());
        let mut chunk = Zeroizing::new([0; 256]);
        let mut wrong = false;
        let mut idle = false;

        if tcflush(self.tty, FlushArg::TCIFLUSH).is_err() {
            return Left::Ended;
        }

        loop {
            if field.tick(Instant::now(), idle) {
                return Left::Replied(DENY);
            }

            let left = self.deadline.saturating_duration_since(Instant::now());
            let size = window_size(self.tty);
            let (frame, fits) = self.question.field(&field, wrong, left, size);

            self.show(frame);

            let event = self.wait(field.is_settling(), &mut *chunk);

            idle = matches!(event, Event::Idle);

            match event {
                Event::Over => return Left::Ended,
                Event::Idle | Event::Read(0) => {}
                Event::Read(n) => {
                    let submitted = field.feed(&chunk[..n], Instant::now());

                    chunk.zeroize();
                    wrong = false;

                    // Out of sight, the phrase cannot be compared.
                    if !submitted || !fits {
                        continue;
                    }

                    match self.run(&mut field, runs) {
                        Some(UnlockExit::Unlocked) => return Left::Replied(UNLOCKED),
                        Some(UnlockExit::Failed(status)) => return Left::Failed(status),
                        Some(UnlockExit::NotStarted) => return Left::Failed(NOT_STARTED),
                        None => return Left::Replied(STARTED),
                        Some(UnlockExit::Locked) => {
                            wrong = true;

                            if tcflush(self.tty, FlushArg::TCIFLUSH).is_err() {
                                return Left::Ended;
                            }
                        }
                    }
                }
            }
        }
    }

    // `None` when the screen has to go before the program has ended.
    fn run(&mut self, field: &mut Field, runs: &mut PipeWriter) -> Option<UnlockExit> {
        let mut chunk = Zeroizing::new([0; 256]);
        let mut esc = EscKey::default();

        // Before the start, so that no crash hides a program that runs.
        if runs.write_all(RUNS).is_err() {
            return Some(UnlockExit::NotStarted);
        }

        let program = self
            .question
            .unlock
            .as_ref()
            .map_or("", |unlock| unlock.program);
        let started = UnlockRun::start(Path::new(program), field.password());

        field.clear();

        let exit = match started {
            Err(_) => UnlockExit::NotStarted,
            Ok(mut run) => loop {
                self.show(self.question.running(window_size(self.tty)));

                if let Some(exit) = run.try_exit() {
                    break exit;
                }

                let event = self.wait(esc.is_settling(), &mut *chunk);

                match event {
                    Event::Over => return None,
                    Event::Idle => {}
                    Event::Read(n) => {
                        esc.feed(&chunk[..n], Instant::now());
                        chunk.zeroize();
                    }
                }

                if esc.tick(Instant::now(), matches!(event, Event::Idle)) {
                    run.terminate();
                }
            },
        };

        // The parent of this process only takes it for still running when this fails.
        if exit != UnlockExit::Unlocked {
            let _ = runs.write_all(RUNS_NOT);
        }

        Some(exit)
    }

    // Before any key is read, so what comes with the end of the request is not used.
    fn wait(&self, settling: bool, chunk: &mut [u8]) -> Event {
        if remaining(self.deadline).is_none() {
            return Event::Over;
        }

        let mut fds = [
            PollFd::new(self.tty, PollFlags::POLLIN),
            PollFd::new(self.stream.as_fd(), PollFlags::POLLIN),
        ];

        match poll(&mut fds, pause(settling)) {
            Ok(0) => return Event::Idle,
            Ok(_) => {}
            // No wait without input, so no Esc key counts.
            Err(Errno::EINTR) => return Event::Read(0),
            Err(_) => return Event::Over,
        }

        if fds[1].revents() != Some(PollFlags::empty()) {
            return Event::Over;
        }

        match read(self.tty, chunk) {
            Ok(n) if n > 0 => Event::Read(n),
            Ok(_) | Err(_) => Event::Over,
        }
    }

    // Shows `frame` while it reads keys and drops them, until none came for `quiet` or, with
    // `esc_closes`, until the Esc key.
    fn swallow(
        &mut self,
        quiet: Duration,
        esc_closes: bool,
        frame: impl Fn(&Question, (u16, u16)) -> Buffer,
    ) {
        let mut chunk = Zeroizing::new([0; 256]);
        let mut esc = EscKey::default();
        let mut last = Instant::now();
        let mut draws = true;

        loop {
            // The keys count more than the frame, whose drawing may be what crashed before.
            if draws {
                draws = panic::catch_unwind(AssertUnwindSafe(|| {
                    self.show(frame(self.question, window_size(self.tty)));
                }))
                .is_ok();
            }

            let mut fds = [PollFd::new(self.tty, PollFlags::POLLIN)];
            let ready = match poll(&mut fds, pause(esc.is_settling())) {
                Ok(ready) => ready > 0,
                Err(Errno::EINTR) => continue,
                Err(_) => return,
            };

            if ready {
                let Some(n) = read(self.tty, &mut *chunk).ok().filter(|&n| n > 0) else {
                    return;
                };

                esc.feed(&chunk[..n], Instant::now());
                chunk.zeroize();
                last = Instant::now();
            }

            // Only after a wait without keys: a stalled pass must not outrun those already typed.
            if !ready && (last.elapsed() >= quiet || (esc.tick(Instant::now(), true) && esc_closes))
            {
                return;
            }
        }
    }

    fn show(&mut self, frame: Buffer) {
        if self.shown.as_ref() != Some(&frame) {
            // The next wait for input shows that the terminal is gone.
            let _ = self.out.write_all(paint(&frame).as_bytes());
            let _ = self.out.flush();
            self.shown = Some(frame);
        }
    }

    // Whether the helper took it.
    fn reply(&self, reply: &str) -> bool {
        let mut stream = self.stream;

        stream.write_all(format!("{reply}\n").as_bytes()).is_ok()
    }

    // The helper switches the client back at the closed stream and then ends this session. When the
    // program ended first, tmux would pick the session the client goes to.
    fn leave(&self, sent: bool) {
        // A failure is ignored: the helper has closed its end, so nobody waits for this one.
        let _ = self.stream.shutdown(Shutdown::Write);

        // Without a requested event only the end of the terminal ends the wait early.
        if sent {
            let _ = poll(
                &mut [PollFd::new(self.tty, PollFlags::empty())],
                PollTimeout::from(CLOSE_WAIT_MS),
            );
        }
    }
}

fn pause(settling: bool) -> PollTimeout {
    PollTimeout::from(if settling { SETTLE_MS } else { TICK_MS })
}

/// Asks the unlock question on `tty` and answers on `stream`. Whether the helper took the answer.
/// The conversation runs in a child process, so that a crash of it leaves this one to take the
/// keys that are still typed. The process must have no other thread.
pub(super) fn ask_to_unlock(
    question: &Question,
    tty: BorrowedFd,
    stream: &UnixStream,
    out: &mut impl Write,
) -> bool {
    let none: libc::c_ulong = 0;

    // The end of the terminal must not keep this process from telling that the program runs.
    // SAFETY: neither call takes a pointer, and no handler is installed.
    let set = unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_IGN) != libc::SIG_ERR
            && libc::prctl(libc::PR_SET_DUMPABLE, none, none, none, none) == 0
    };

    if !set {
        return false;
    }

    let Ok((mut run_states, mut runs)) = io::pipe() else {
        return false;
    };
    // SAFETY: the process has no other thread, whose locks the child could wait for.
    let child = unsafe { libc::fork() };

    if child < 0 {
        return false;
    }

    if child == 0 {
        // Without a message, which would be drawn over the screen, and without unwinding.
        panic::set_hook(Box::new(|_| process::abort()));
        drop(run_states);

        let sent = converse_and_unlock(question, tty, stream, out, &mut runs);

        process::exit(i32::from(!sent));
    }

    // It would be drawn over the screen here too, see `Screen::swallow`.
    panic::set_hook(Box::new(|_| {}));
    drop(runs);

    match ended_with(child) {
        Some(0) => return true,
        Some(1) => return false,
        Some(_) | None => {}
    }

    let mut states = Vec::new();
    // Closed with the child, so it ends. What cannot be read counts as a program that runs.
    let running = run_states.read_to_end(&mut states).is_err() || states.ends_with(RUNS);
    let mut screen = Screen {
        question,
        deadline: Instant::now(),
        tty,
        stream,
        out,
        shown: None,
    };

    let sent = if running {
        let sent = screen.reply(STARTED);

        screen.swallow(QUIET, false, |q, size| q.running(size));

        sent
    } else {
        screen.swallow(FIELD_ENDED_QUIET, true, |q, size| q.note(FIELD_ENDED, size));

        screen.reply(EXPIRED)
    };

    screen.leave(sent);

    sent
}

// The exit status of `child`, `None` when a signal ended it or there is none.
fn ended_with(child: libc::pid_t) -> Option<i32> {
    let mut status = 0;

    loop {
        // SAFETY: waitpid writes the status into the integer it is given.
        if unsafe { libc::waitpid(child, &mut status, 0) } == child {
            return libc::WIFEXITED(status).then(|| libc::WEXITSTATUS(status));
        }

        if Errno::last() != Errno::EINTR {
            return None;
        }
    }
}

fn converse_and_unlock(
    question: &Question,
    tty: BorrowedFd,
    stream: &UnixStream,
    out: &mut impl Write,
    runs: &mut PipeWriter,
) -> bool {
    // A failure of these is ignored: the terminal may be gone, which the first read shows.
    let _ = out.write_all(REPORTS_ON);
    let sent = unlock(question, tty, stream, out, runs);
    let _ = out.write_all(REPORTS_OFF);
    let _ = out.flush();

    sent
}

fn unlock(
    question: &Question,
    tty: BorrowedFd,
    stream: &UnixStream,
    out: &mut impl Write,
    runs: &mut PipeWriter,
) -> bool {
    let deadline = Instant::now() + Duration::from_secs(question.timeout.into());
    let mut question = question.clone();

    loop {
        let chosen = converse(&question, deadline, tty, stream, out);
        let mut screen = Screen {
            question: &question,
            deadline,
            tty,
            stream,
            out,
            shown: None,
        };
        let sent = match chosen.as_deref() {
            Some(UNLOCK) => match screen.password(runs) {
                Left::Failed(status) => {
                    if let Some(unlock) = &mut question.unlock {
                        unlock.failed = Some(status);
                    }

                    continue;
                }
                Left::Replied(reply) => {
                    let sent = screen.reply(reply);

                    screen.swallow(QUIET, false, |q, size| {
                        if reply == DENY {
                            q.note(DENIED, size)
                        } else {
                            q.running(size)
                        }
                    });

                    sent
                }
                Left::Ended => {
                    screen.swallow(FIELD_ENDED_QUIET, true, |q, size| q.note(FIELD_ENDED, size));

                    screen.reply(EXPIRED)
                }
            },
            Some(DENY) => screen.reply(DENY),
            _ => {
                screen.swallow(ENDED_QUIET, true, |q, size| q.note(ENDED, size));

                screen.reply(EXPIRED)
            }
        };

        screen.leave(sent);

        return sent;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::{env, fs, str, thread};

    use nix::pty::openpty;
    use nix::sys::termios::{SetArg, tcgetattr, tcsetattr};
    use nix::unistd::geteuid;
    use test_support::{WAIT, bash, install_executable, short_socket_dir, unique, wait_until};

    use super::*;
    use crate::answer::Unlocking;
    use crate::prompt::Prompt;
    use crate::terminal::fixture::{beside, question, terminal};
    use crate::terminal::program::prompt_program;
    use crate::terminal::tty::raw_mode;
    use crate::terminal::unlock_frames::{NOTICE, RUNNING, WRONG};
    use crate::terminal::wire::{encode, parse, read_frame};

    const PHRASE: &str = "blue heron 42";
    const SOCKET: &str = "HOST_PROMPT_TEST_SOCKET";
    const PANIC: &str = "HOST_PROMPT_TEST_PANIC";
    const TITLE: &str = "--title=Vault locked";
    const TEXT: &str = "Claude jail claude-jail-7 in /r/x asks for the SSH keys.\n» git push";
    const CHOICE: &str = "> Unlock";
    const FIELD: &str = "Master password";
    const GONE: &str = "This request has ended.";
    // The word order keeps it from being the unlock program's own output.
    const TMUX: &str = r#"#!@bash@
args=()
while (($#)); do
  if [[ $1 == -- && ${3-} == prompt ]]; then
    args+=(-- env "HOST_PROMPT_TEST_SOCKET=$4" "HOST_PROMPT_TEST_PANIC=@panic@" "$2" --exact --ignored --nocapture
      --test-threads=1 terminal::unlock_screen::tests::the_prompt_program)
    break
  fi
  args+=("$1")
  shift
done
exec tmux -S '@base@/inner' "${args[@]}"
"#;

    /// A session whose pane records what is typed into it, a client of it in the pane of a second
    /// tmux server, and an unlock program that keeps what it reads.
    struct Fixture {
        base: PathBuf,
        prompt: Prompt,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            Self::sized(name, 80, 24, "")
        }

        fn sized(name: &str, cols: u16, rows: u16, panic: &str) -> Self {
            let bin = env::temp_dir().join(unique(&format!("host-prompt-screen-{name}")));

            fs::create_dir(&bin).unwrap();

            let base = short_socket_dir(&bin);
            let fill = |script: &str| {
                script
                    .replace("@bash@", &bash().to_string_lossy())
                    .replace("@base@", &base.to_string_lossy())
                    .replace("@panic@", panic)
            };

            install_executable(&bin.join("tmux"), &fill(TMUX));
            install_executable(
                &bin.join("unlock"),
                &fill(
                    r#"#!@bash@
trap 'echo term >> "@base@/log"; exit 9' TERM
IFS= read -r -d '' password
printf 'run <%s>\n' "$password" >> '@base@/log'
while [[ ! -e @base@/exit ]]; do read -r -t 0.05 <> <(:); done
status=$(< '@base@/exit')
echo "exit $status" >> '@base@/log'
exit "$status"
"#,
                ),
            );

            let mut fixture = Self {
                base,
                prompt: Prompt::new(PathBuf::new(), 60),
            };
            let size = [
                "-x".to_string(),
                cols.to_string(),
                "-y".to_string(),
                rows.to_string(),
            ];
            let size = size.each_ref().map(String::as_str);
            let below = format!(
                "stty raw -echo; exec cat > '{}/below'",
                fixture.base.display()
            );
            let options: Vec<&str> = "set-option -s escape-time 0 ; set-option -g status off ; \
                 set-option -g detach-on-destroy off ;"
                .split_whitespace()
                .collect();

            for (server, command) in [("inner", below), ("outer", fixture.attach())] {
                fixture.tmux(
                    server,
                    &[
                        &["-f", "/dev/null"][..],
                        &["start-server", ";"],
                        &options,
                        &["new-session", "-d"],
                        &size,
                        &["--", &command],
                    ]
                    .concat(),
                );
            }

            fixture.clients(1);

            let ids = fixture.tmux("inner", &["display-message", "-p", "#{pid} #{pane_id}"]);
            let (server, pane) = ids.trim().split_once(' ').unwrap();

            fixture.prompt.terminal = Some(terminal(
                bin.join("tmux"),
                server,
                pane,
                fixture.base.join("claude-prompt"),
            ));

            fixture
        }

        fn attach(&self) -> String {
            format!(
                "TMUX= exec tmux -u -S '{}/inner' attach",
                self.base.display()
            )
        }

        fn tmux(&self, server: &str, args: &[&str]) -> String {
            let out = Command::new("tmux")
                .arg("-u")
                .arg("-S")
                .arg(self.base.join(server))
                .args(args)
                .env_remove("TMUX")
                .output()
                .unwrap();

            assert!(
                out.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );

            String::from_utf8(out.stdout).unwrap()
        }

        fn clients(&self, count: usize) {
            assert!(wait_until(
                || self.tmux("inner", &["list-clients"]).lines().count() == count,
                WAIT
            ));
        }

        fn ask(&self, seconds: u64, alive: &dyn Fn() -> bool) -> Option<Unlocking> {
            self.prompt.unlock(
                &self.program(),
                PHRASE,
                &[TITLE],
                TEXT,
                Instant::now() + Duration::from_secs(seconds),
                alive,
            )
        }

        fn program(&self) -> PathBuf {
            let tmux = &self.prompt.terminal.as_ref().unwrap().tmux;

            tmux.with_file_name("unlock")
        }

        // On the client in window `window` of the outer server, the first of which is 0.
        fn type_on(&self, window: usize, keys: &str) {
            self.tmux(
                "outer",
                &["send-keys", "-t", &format!(":{window}"), "-l", "--", keys],
            );
        }

        fn keys(&self, keys: &str) {
            self.type_on(0, keys);
        }

        fn screen_on(&self, window: usize) -> String {
            self.tmux(
                "outer",
                &["capture-pane", "-p", "-t", &format!(":{window}")],
            )
        }

        fn see(&self, text: &str) -> String {
            self.see_on(0, text)
        }

        fn see_on(&self, window: usize, text: &str) -> String {
            let mut screen = String::new();
            let seen = wait_until(
                || {
                    screen = self.screen_on(window);
                    screen.contains(text)
                },
                20,
            );

            assert!(seen, "no {text:?} in\n{screen}");

            screen
        }

        fn open_field(&self) {
            self.open_field_on(0);
        }

        fn open_field_on(&self, window: usize) {
            self.see_on(window, CHOICE);
            assert!(wait_until(
                || !self.screen_on(window).contains("Wait 1 s"),
                20
            ));
            self.type_on(window, "\r");
            self.see_on(window, FIELD);
        }

        fn exit(&self, status: &str) {
            fs::write(self.base.join("exit.new"), status).unwrap();
            fs::rename(self.base.join("exit.new"), self.base.join("exit")).unwrap();
        }

        fn log(&self) -> String {
            fs::read_to_string(self.base.join("log")).unwrap_or_default()
        }

        fn logged(&self, text: &str) {
            assert!(
                wait_until(|| self.log().contains(text), 20),
                "{}",
                self.log()
            );
        }

        fn is_locked(&self) -> bool {
            self.prompt.terminal.as_ref().unwrap().is_busy()
        }

        fn on_prompt(&self) -> bool {
            self.tmux("inner", &["list-clients", "-F", "#{session_id}"])
                .lines()
                .any(|session| session != "$0")
        }

        // The pane below got nothing until now, and would have recorded it.
        fn nothing_reached_the_pane_below(&self) {
            assert!(wait_until(|| !self.on_prompt(), 20));
            thread::sleep(Duration::from_millis(300));
            self.keys("~");

            let below = || fs::read_to_string(self.base.join("below")).unwrap();

            assert!(wait_until(|| below().contains('~'), 20));
            assert_eq!(below(), "~");
        }

        // How long the screen stays from now on.
        fn closes(&self) -> Duration {
            let begun = Instant::now();

            assert!(wait_until(|| !self.on_prompt(), 20));

            begun.elapsed()
        }

        fn kill_conversing(&self, signal: &str) {
            let killed = Command::new("kill")
                .args(["-s", signal, &self.conversing().to_string()])
                .status();

            assert!(killed.unwrap().success());
        }

        // The process that converses, a child of the one in the prompt's pane.
        fn conversing(&self) -> u32 {
            let panes = self.tmux(
                "inner",
                &["list-panes", "-a", "-F", "#{session_id} #{pane_pid}"],
            );
            let pane = panes
                .lines()
                .find_map(|line| line.split_once(' ').filter(|(session, _)| *session != "$0"))
                .unwrap()
                .1;

            child_of(pane.parse().unwrap()).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            for server in ["outer", "inner"] {
                let _ = Command::new("tmux")
                    .arg("-S")
                    .arg(self.base.join(server))
                    .arg("kill-server")
                    .stderr(Stdio::null())
                    .status();
            }

            // The programs of a failed test end too.
            let _ = fs::write(self.base.join("exit"), "0");
        }
    }

    fn child_of(parent: u32) -> Option<u32> {
        fs::read_dir("/proc").unwrap().flatten().find_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            let stat = fs::read_to_string(entry.path().join("stat")).ok()?;
            let of = stat.rsplit_once(") ")?.1.split(' ').nth(1)?;

            (of == parent.to_string()).then_some(pid)
        })
    }

    // Panics on a write that holds one of the texts, which `|` separates.
    struct PanicsOn<'a, W>(&'a mut W, &'a str);

    impl<W: Write> Write for PanicsOn<'_, W> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let text = String::from_utf8_lossy(bytes);

            assert!(!self.1.split('|').any(|part| text.contains(part)));

            self.0.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    #[test]
    #[ignore = "the prompt program of the other tests, which run it in tmux"]
    fn the_prompt_program() {
        let socket = PathBuf::from(env::var_os(SOCKET).unwrap());
        let panic = env::var(PANIC).unwrap();

        if panic.is_empty() {
            process::exit(prompt_program(&socket));
        }

        let mut stream = UnixStream::connect(socket).unwrap();
        let frame = read_frame(&mut stream).unwrap();
        let question = parse(str::from_utf8(&frame).unwrap()).unwrap();

        assert!(
            Command::new("stty")
                .args(["raw", "-echo"])
                .status()
                .unwrap()
                .success()
        );

        let sent = ask_to_unlock(
            &question,
            io::stdin().as_fd(),
            &stream,
            &mut PanicsOn(&mut io::stdout().lock(), &panic),
        );

        process::exit(i32::from(!sent));
    }

    // Asks on another thread while `user` acts, and returns the answer and what `user` returned.
    fn meanwhile<T>(
        fixture: &Fixture,
        seconds: u64,
        alive: &AtomicBool,
        user: impl FnOnce() -> T,
    ) -> (Option<Unlocking>, T) {
        thread::scope(|s| {
            let asked = s.spawn(|| fixture.ask(seconds, &|| alive.load(Ordering::SeqCst)));
            let user = user();

            (asked.join().unwrap(), user)
        })
    }

    #[test]
    fn the_password_goes_to_the_program_and_nowhere_else() {
        let f = Fixture::new("unlocks");
        let (answer, ()) = meanwhile(&f, 60, &AtomicBool::new(true), || {
            let choice = f.see(CHOICE);

            assert!(choice.contains("Your phrase: blue heron 42"), "{choice}");
            assert!(choice.contains(NOTICE) && choice.contains("Vault locked"));
            assert!(choice.contains("| » git push") && choice.contains("  Deny"));
            f.open_field();

            // Owned by root as long as no other process of the user may read its memory.
            let conversing = Path::new("/proc").join(f.conversing().to_string());

            assert_ne!(
                fs::metadata(conversing.join("mem")).unwrap().uid(),
                geteuid().as_raw()
            );

            f.exit("4");
            f.keys("wröng");
            assert!(f.see("│ *****   ").contains("┌────"));
            f.keys("\r");
            f.see(WRONG);
            fs::remove_file(f.base.join("exit")).unwrap();
            f.keys("hunter2");
            f.see("│ *******   ");
            f.keys("\r");
            f.see(RUNNING);
            f.logged("run <hunter2>");
            f.exit("0");
            f.logged("exit 0");

            for _ in 0..5 {
                f.keys("late");
                thread::sleep(Duration::from_millis(500));
                assert!(f.on_prompt() && f.is_locked());
            }
        });

        assert_eq!(answer, Some(Unlocking::Unlocked));
        assert_eq!(f.log(), "run <wröng>\nexit 4\nrun <hunter2>\nexit 0\n");
        f.nothing_reached_the_pane_below();
    }

    #[test]
    fn a_failure_returns_to_the_choice_and_esc_there_denies() {
        let f = Fixture::new("fails");

        f.exit("1");

        let (answer, ()) = meanwhile(&f, 60, &AtomicBool::new(true), || {
            f.open_field();
            f.keys("hunter2\rmore");
            f.see("The unlock program failed (status 1).");
            f.see(CHOICE);
            thread::sleep(Duration::from_millis(1500));
            f.keys("\x1b");
        });

        assert_eq!(answer, Some(Unlocking::Denied));
        assert_eq!(f.log(), "run <hunter2>\nexit 1\n");
        f.nothing_reached_the_pane_below();
    }

    #[test]
    fn a_resize_keeps_the_input_and_enter_waits_until_the_phrase_fits() {
        let f = Fixture::new("resize");
        let resize = |cols: &str, rows: &str| {
            f.tmux(
                "outer",
                &["resize-window", "-t", ":0", "-x", cols, "-y", rows],
            );
        };

        f.exit("0");

        let (answer, ()) = meanwhile(&f, 60, &AtomicBool::new(true), || {
            f.open_field();
            f.keys("hunt");
            f.see("│ ****   ");
            resize("30", "8");
            f.see("too small");
            f.keys("er\r");
            thread::sleep(Duration::from_millis(500));
            resize("40", "15");
            assert!(f.see("│ ******   ").contains("Your phrase: blue heron 42"));
            assert_eq!(f.log(), "");
            f.keys("2\r");
        });

        assert_eq!(answer, Some(Unlocking::Unlocked));
        assert_eq!(f.log(), "run <hunter2>\nexit 0\n");
    }

    #[test]
    fn esc_in_the_field_denies_and_takes_the_keys_behind_it() {
        let f = Fixture::new("denies");
        let (answer, ()) = meanwhile(&f, 60, &AtomicBool::new(true), || {
            f.open_field();
            f.keys("hunt");
            f.keys("\x1b");
            // The client holds the byte for a moment, as it may start the sequence of a key.
            let screen = f.see(DENIED);

            assert!(!screen.contains('*') && !screen.contains("Enter unlocks"));
            f.keys("er2\r");
        });

        assert_eq!(answer, Some(Unlocking::Denied));
        assert_eq!(f.log(), "");
        f.nothing_reached_the_pane_below();
    }

    #[test]
    fn esc_stops_the_program() {
        let f = Fixture::new("stops");
        let (answer, ()) = meanwhile(&f, 60, &AtomicBool::new(true), || {
            f.open_field();
            f.keys("hunter2\r");
            f.logged("run");
            f.keys("\x1b");
            f.see("The unlock program failed (status 9).");
            thread::sleep(Duration::from_millis(1500));
            f.keys("\x1b");
        });

        assert_eq!(answer, Some(Unlocking::Denied));
        assert_eq!(f.log(), "run <hunter2>\nterm\n");
    }

    // The rest of the password, typed on the screen that says that the request has ended.
    fn finishes_typing(f: &Fixture) {
        f.see(GONE);
        assert!(!f.screen_on(0).contains('*'));
        f.keys("er2\r");
        thread::sleep(Duration::from_secs(3));
        assert!(f.on_prompt() && f.is_locked());
        f.see(GONE);
        f.keys("\x1b");
    }

    #[test]
    fn a_request_that_ends_during_the_password_keeps_the_screen_until_esc() {
        let f = Fixture::new("gone");
        let alive = AtomicBool::new(true);
        let (answer, ()) = meanwhile(&f, 60, &alive, || {
            f.open_field();
            f.keys("hunt");
            f.see("****");
            alive.store(false, Ordering::SeqCst);
            finishes_typing(&f);
        });

        assert_eq!(answer, Some(Unlocking::Ended));
        assert_eq!(f.log(), "");
        f.nothing_reached_the_pane_below();
    }

    #[test]
    fn a_deadline_during_the_password_keeps_the_screen_until_esc() {
        let f = Fixture::new("late");
        let (answer, ()) = meanwhile(&f, 6, &AtomicBool::new(true), || {
            f.open_field();
            f.keys("hunt");
            finishes_typing(&f);
        });

        assert_eq!(answer, Some(Unlocking::Ended));
        assert_eq!(f.log(), "");
        f.nothing_reached_the_pane_below();
    }

    #[test]
    fn a_newer_client_gets_the_question_only_after_the_older_one_is_done() {
        let f = Fixture::new("newer");

        f.exit("0");

        let (answer, ()) = meanwhile(&f, 90, &AtomicBool::new(true), || {
            f.open_field();
            f.keys("hunt");
            f.tmux("outer", &["new-window", "-d", "--", &f.attach()]);
            f.clients(2);
            f.see(GONE);
            f.keys("er2\r");
            thread::sleep(Duration::from_secs(3));
            f.see(GONE);
            assert!(f.is_locked());
            f.keys("\x1b");
            f.open_field_on(1);
            f.type_on(1, "hunter2\r");
        });

        assert_eq!(answer, Some(Unlocking::Unlocked));
        assert_eq!(f.log(), "run <hunter2>\nexit 0\n");
        f.nothing_reached_the_pane_below();
    }

    #[test]
    fn whatever_ends_the_request_while_the_program_runs_starts_no_second_one() {
        for end in ["gone", "deadline", "newer", "detached"] {
            let f = Fixture::new(&format!("running-{end}"));
            let alive = AtomicBool::new(true);
            let seconds = if end == "deadline" { 6 } else { 60 };
            let (answer, ()) = meanwhile(&f, seconds, &alive, || {
                f.open_field();
                f.keys("hunter2\r");
                f.logged("run");

                match end {
                    "gone" => alive.store(false, Ordering::SeqCst),
                    "newer" => {
                        f.tmux("outer", &["new-window", "-d", "--", &f.attach()]);
                    }
                    "detached" => {
                        f.tmux("inner", &["detach-client", "-a", "-s", "$0"]);
                        f.tmux("inner", &["detach-client", "-s", "$1"]);
                    }
                    _ => {}
                }

                // The keys keep the screen, so none of them comes after it.
                if end != "detached" {
                    let begun = Instant::now();
                    let ended = Duration::from_secs(if end == "deadline" { 8 } else { 4 });

                    while begun.elapsed() < ended {
                        f.keys("x");
                        thread::sleep(Duration::from_millis(200));
                        assert!(f.on_prompt() && f.is_locked(), "{end}");
                    }
                }
            });

            assert_eq!(answer, Some(Unlocking::Started), "{end}");
            f.exit("0");
            f.logged("exit 0");
            assert_eq!(f.log().matches("run").count(), 1, "{end}");

            if end != "detached" {
                f.nothing_reached_the_pane_below();
            }
        }
    }

    #[test]
    fn a_crash_of_the_conversation_keeps_the_screen_until_esc() {
        for signal in ["KILL", "ABRT"] {
            let f = Fixture::new("crash");
            let (answer, ()) = meanwhile(&f, 60, &AtomicBool::new(true), || {
                f.open_field();
                f.keys("hunt");
                f.see("****");
                f.kill_conversing(signal);
                finishes_typing(&f);
            });

            assert_eq!(answer, Some(Unlocking::Ended));
            f.nothing_reached_the_pane_below();
        }
    }

    #[test]
    fn a_crash_while_the_program_runs_closes_the_screen_once_no_key_comes() {
        let f = Fixture::new("crash-runs");
        let (answer, closed_after) = meanwhile(&f, 60, &AtomicBool::new(true), || {
            f.open_field();
            f.keys("hunter2\r");
            f.logged("run");
            f.kill_conversing("KILL");

            for _ in 0..8 {
                f.keys("late");
                thread::sleep(Duration::from_millis(300));
                assert!(f.on_prompt());
                f.see(RUNNING);
            }

            f.closes()
        });

        assert_eq!(answer, Some(Unlocking::Started));
        assert!(closed_after < Duration::from_secs(10), "{closed_after:?}");
        f.exit("0");
        f.logged("exit 0");
        f.nothing_reached_the_pane_below();
    }

    #[test]
    fn a_panic_of_the_conversation_keeps_the_screen_until_esc() {
        let f = Fixture::sized("panic", 80, 24, "****");
        let (answer, ()) = meanwhile(&f, 60, &AtomicBool::new(true), || {
            f.open_field();
            f.keys("hunt");
            assert!(!f.see(GONE).contains("panicked"));
            finishes_typing(&f);
        });

        assert_eq!(answer, Some(Unlocking::Ended));
        f.nothing_reached_the_pane_below();
    }

    #[test]
    fn a_frame_that_cannot_be_drawn_does_not_stop_the_screen_from_taking_keys() {
        let f = Fixture::sized("panic-twice", 80, 24, "****|has ended");
        let (answer, ()) = meanwhile(&f, 60, &AtomicBool::new(true), || {
            f.open_field();
            f.keys("hunt");
            thread::sleep(Duration::from_secs(1));
            f.keys("er2\r");
            thread::sleep(Duration::from_secs(3));
            assert!(f.on_prompt() && f.is_locked());
            assert!(!f.see(FIELD).contains("panicked"));
            f.keys("\x1b");
        });

        assert_eq!(answer, Some(Unlocking::Ended));
        assert_eq!(f.log(), "");
        f.nothing_reached_the_pane_below();
    }

    #[test]
    fn a_request_that_ends_during_the_choice_takes_keys_until_none_come() {
        for end in ["gone", "deadline"] {
            let f = Fixture::new(&format!("choice-{end}"));
            let alive = AtomicBool::new(true);
            let seconds = if end == "deadline" { 4 } else { 60 };
            let (answer, closed_after) = meanwhile(&f, seconds, &alive, || {
                f.see(CHOICE);
                alive.store(end != "gone", Ordering::SeqCst);

                let screen = f.see(GONE);

                assert!(!screen.contains("Esc closes") && !screen.contains(CHOICE));

                for _ in 0..8 {
                    f.keys("\rhunter2\r");
                    thread::sleep(Duration::from_millis(500));
                    f.see(GONE);
                    assert!(f.on_prompt() && f.is_locked(), "{end}");
                }

                f.closes()
            });

            assert_eq!(answer, Some(Unlocking::Ended), "{end}");
            assert!(closed_after > Duration::from_secs(2), "{closed_after:?}");
            assert_eq!(f.log(), "");
            f.nothing_reached_the_pane_below();
        }
    }

    #[test]
    fn esc_closes_a_choice_whose_request_has_ended() {
        let f = Fixture::new("choice-esc");
        let alive = AtomicBool::new(true);
        let (answer, closed_after) = meanwhile(&f, 60, &alive, || {
            f.see(CHOICE);
            alive.store(false, Ordering::SeqCst);
            f.see(GONE);
            f.keys("\x1b");
            f.closes()
        });

        assert_eq!(answer, Some(Unlocking::Ended));
        assert!(
            closed_after < Duration::from_millis(2500),
            "{closed_after:?}"
        );
        f.nothing_reached_the_pane_below();
    }

    #[test]
    fn a_newer_client_during_the_choice_is_asked_from_the_choice() {
        let f = Fixture::new("choice-newer");

        f.exit("0");

        let (answer, ()) = meanwhile(&f, 90, &AtomicBool::new(true), || {
            f.see(CHOICE);
            f.tmux("outer", &["new-window", "-d", "--", &f.attach()]);
            f.see(GONE);
            f.keys("hunter1\r");
            f.open_field_on(1);
            f.type_on(1, "hunter2\r");
        });

        assert_eq!(answer, Some(Unlocking::Unlocked));
        assert_eq!(f.log(), "run <hunter2>\nexit 0\n");
        f.nothing_reached_the_pane_below();
    }

    #[test]
    fn enter_on_deny_denies() {
        let f = Fixture::new("choice-deny");
        let (answer, ()) = meanwhile(&f, 60, &AtomicBool::new(true), || {
            f.see(CHOICE);
            assert!(wait_until(|| !f.screen_on(0).contains("Wait 1 s"), 20));
            f.keys("\x1b[B");
            f.see("> Deny");
            f.keys("\r");
        });

        assert_eq!(answer, Some(Unlocking::Denied));
        assert_eq!(f.log(), "");
        f.nothing_reached_the_pane_below();
    }

    #[test]
    fn a_program_that_cannot_start_returns_to_the_choice() {
        let f = Fixture::new("missing");

        fs::remove_file(f.program()).unwrap();

        let (answer, ()) = meanwhile(&f, 60, &AtomicBool::new(true), || {
            f.open_field();
            f.keys("hunter2\r");
            assert!(
                f.see("The unlock program failed (status 127).")
                    .contains(CHOICE)
            );
            thread::sleep(Duration::from_millis(1500));
            f.keys("\x1b");
        });

        assert_eq!(answer, Some(Unlocking::Denied));
        f.nothing_reached_the_pane_below();
    }

    // How long the screen takes keys, each typed after so many milliseconds, and what it draws.
    fn swallowed(typed: &[(u64, &[u8])], esc_closes: bool) -> (Duration, String) {
        let pty = openpty(None, None).unwrap();
        let mode = raw_mode(&tcgetattr(&pty.slave).unwrap());
        let (stream, _helper) = UnixStream::pair().unwrap();
        let mut out = Vec::new();

        tcsetattr(&pty.slave, SetArg::TCSANOW, &mode).unwrap();

        let took = thread::scope(|s| {
            let screen = s.spawn(|| {
                let begun = Instant::now();
                let mut screen = Screen {
                    question: &question(false, "", "run?"),
                    deadline: begun,
                    tty: pty.slave.as_fd(),
                    stream: &stream,
                    out: &mut out,
                    shown: None,
                };

                screen.swallow(Duration::from_secs(2), esc_closes, |q, _| {
                    q.note(FIELD_ENDED, (80, 24))
                });

                begun.elapsed()
            });

            for (after, keys) in typed {
                thread::sleep(Duration::from_millis(*after));
                assert_eq!(nix::unistd::write(&pty.master, keys), Ok(keys.len()));
            }

            screen.join().unwrap()
        });

        (took, String::from_utf8(out).unwrap())
    }

    #[test]
    fn an_ended_screen_closes_after_its_quiet_time_or_on_esc() {
        let secs = Duration::from_secs_f64;
        let (idle, out) = swallowed(&[], true);

        assert!(out.contains(FIELD_ENDED));
        assert!(idle >= secs(2.0));
        assert!(swallowed(&[(1000, b"x"), (1000, b"\r")], true).0 >= secs(4.0));
        assert!(swallowed(&[(100, b"\x1b")], true).0 < secs(1.5));
        assert!(swallowed(&[(100, b"\x1b[A")], true).0 >= secs(2.1));
        assert!(swallowed(&[(100, b"\x1b")], false).0 >= secs(2.1));
    }

    #[test]
    fn a_helper_that_crashes_leaves_the_screen_until_esc() {
        for runs in [false, true] {
            let f = Fixture::new("helper");
            let terminal = f.prompt.terminal.as_ref().unwrap();
            let socket = f.base.join("socket");
            let listener = UnixListener::bind(&socket).unwrap();
            let program = f.program();
            let cells = [program.to_str().unwrap(), PHRASE];
            let question = encode(UNLOCK, 60, &[TITLE], TEXT, "", &cells).unwrap();
            let made = terminal
                .new_session()
                .arg(env::current_exe().unwrap())
                .arg("prompt")
                .arg(&socket)
                .output()
                .unwrap();
            let session = String::from_utf8(made.stdout).unwrap();
            let (mut helper, _) = listener.accept().unwrap();

            helper.write_all(&question).unwrap();
            f.tmux("inner", &["switch-client", "-t", session.trim()]);
            f.open_field();
            f.keys("hunt");
            f.see("****");

            if runs {
                f.keys("\r");
                f.logged("run <hunt>");
            }

            drop(helper);

            if runs {
                thread::sleep(Duration::from_millis(500));
                f.keys("late");
            } else {
                f.see(GONE);
                f.keys("er2\r");
                thread::sleep(Duration::from_secs(3));
                f.see(GONE);
                f.keys("\x1b");
            }

            f.nothing_reached_the_pane_below();
        }
    }

    #[test]
    fn another_question_waits_while_the_ended_screen_is_open() {
        let f = Fixture::new("queue");
        let alive = AtomicBool::new(true);
        let other = beside(&f.prompt, PathBuf::new(), 60);
        let left = Cell::new(false);

        let (answer, second) = meanwhile(&f, 60, &alive, || {
            f.open_field();
            f.keys("hunt");
            alive.store(false, Ordering::SeqCst);
            f.see(GONE);

            let begun = Instant::now();
            let second = other.unlock(
                &f.program(),
                PHRASE,
                &[TITLE],
                TEXT,
                begun + Duration::from_secs(40),
                &|| {
                    if begun.elapsed() > Duration::from_secs(4) && !left.replace(true) {
                        f.see(GONE);
                    }

                    begun.elapsed() < Duration::from_secs(6)
                },
            );

            f.keys("\x1b");
            second
        });

        assert!(left.get());
        assert_eq!(
            (answer, second),
            (Some(Unlocking::Ended), Some(Unlocking::Ended))
        );
        f.nothing_reached_the_pane_below();
    }

    #[test]
    fn there_is_no_unlock_without_a_terminal() {
        let prompt = Prompt::new(PathBuf::new(), 5);
        let soon = Instant::now() + Duration::from_secs(5);

        assert!(!prompt.has_terminal());
        assert_eq!(
            prompt.unlock(Path::new("/bin/unlock"), PHRASE, &[], "", soon, &|| true),
            None
        );
    }
}
