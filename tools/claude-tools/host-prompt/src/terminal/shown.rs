//! The tmux session a question is shown in, and the client that is switched to it.

use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, fs, io, mem, str, thread};

use host_service::wait;

use super::display::{Client, TMUX_TIMEOUT, Terminal, is_id};
use super::program::PROMPT_ARG;
use super::wire::{CONNECT_TIMEOUT, Exchange, Heard};
use crate::answer::Answer;
use crate::limits::OUTPUT_LIMIT;

const CLOSE_WAIT: Duration = Duration::from_secs(5);
const DENY: &str = "deny";

pub(super) enum Outcome {
    Answered(String),
    Unanswered(Answer),
    Moved,
}

pub(super) enum Place {
    OnPrompt,
    Shared,
    Elsewhere,
    Detached,
}

pub(super) struct Shown<'a> {
    pub(super) terminal: &'a Terminal,
    pub(super) client: &'a Client,
    // The meta pane whose lock is held beside the one of `terminal`.
    pub(super) view: Option<&'a Terminal>,
    pub(super) socket: &'a Path,
    pub(super) session: Option<String>,
    pub(super) borrowed: bool,
    pub(super) guests: Vec<Client>,
    // Whether keys typed while attaching may have reached the prompt, so no reply counts any more.
    pub(super) stray_keys: bool,
    // Whether the last look failed, so that it may have missed such keys or a newer client.
    pub(super) unclear: bool,
}

impl Shown<'_> {
    fn tmux(&self, args: &[&str]) -> bool {
        wait(
            self.terminal.command().args(args),
            Instant::now() + TMUX_TIMEOUT,
            OUTPUT_LIMIT,
        )
        .is_some_and(|(status, _)| status.success())
    }

    pub(super) fn open(&mut self) -> Option<UnixStream> {
        let exe = env::current_exe().ok()?;
        // Usually there is none, and one that stays makes the bind fail.
        let _ = fs::remove_file(self.socket);
        let listener = UnixListener::bind(self.socket).ok()?;
        let (status, out) = wait(
            self.terminal
                .new_session()
                .arg(&exe)
                .arg(PROMPT_ARG)
                .arg(self.socket),
            Instant::now() + TMUX_TIMEOUT,
            OUTPUT_LIMIT,
        )?;
        let session = str::from_utf8(&out).ok()?.strip_suffix('\n')?;

        if !is_id(session, '$') {
            return None;
        }

        self.session = Some(session.to_string());
        self.borrowed = true;

        if !status.success()
            || !self.tmux(&["switch-client", "-c", &self.client.name, "-t", session])
        {
            return None;
        }

        accept(&listener, Instant::now() + CONNECT_TIMEOUT)
    }

    pub(super) fn place(&mut self) -> Option<Place> {
        let clients = self.terminal.server_clients()?;
        let (here, elsewhere): (Vec<Client>, Vec<Client>) = clients
            .into_iter()
            .partition(|client| Some(&client.session) == self.session.as_ref());
        let (own, guests): (Vec<Client>, Vec<Client>) =
            here.into_iter().partition(|client| client.is(self.client));

        self.stray_keys |= !guests.is_empty();
        self.guests = guests;
        self.borrowed &= !own.is_empty();

        Some(if own.is_empty() {
            if elsewhere.iter().any(|client| client.is(self.client)) {
                Place::Elsewhere
            } else {
                Place::Detached
            }
        } else if self.guests.is_empty() {
            Place::OnPrompt
        } else {
            Place::Shared
        })
    }

    fn return_clients(&mut self) {
        let own = mem::take(&mut self.borrowed).then_some(self.client);

        for client in own.into_iter().chain(&mem::take(&mut self.guests)) {
            self.tmux(&[
                "switch-client",
                "-c",
                &client.name,
                "-t",
                &self.client.session,
            ]);
        }
    }

    pub(super) fn ran_out(&mut self) -> Outcome {
        Outcome::Unanswered(match self.place() {
            Some(Place::Detached) => Answer::NoTerminal,
            Some(Place::OnPrompt | Place::Shared | Place::Elsewhere) | None => Answer::Denied,
        })
    }

    // Whether `reply` is a denial that only the user it was shown to can have given.
    pub(super) fn is_denial(&self, reply: &str) -> bool {
        reply == DENY && !self.stray_keys && !self.unclear
    }

    // The program ends at the half-closed stream, so what it sent before is read here and nothing
    // comes later. A denial the user gave still counts; anything else is asked again where the
    // question goes.
    pub(super) fn take_down(&mut self, exchange: &mut Exchange) -> Outcome {
        self.return_clients();

        // A program that has already ended reads as closed below.
        let _ = exchange.stream.shutdown(Shutdown::Write);

        match exchange.hear(Instant::now() + CLOSE_WAIT) {
            Heard::Reply(reply) if self.is_denial(&reply) => Outcome::Answered(reply),
            Heard::Reply(_) | Heard::Nothing | Heard::Closed => Outcome::Moved,
        }
    }
}

impl Drop for Shown<'_> {
    fn drop(&mut self) {
        // A client whose session is destroyed may be detached, so every one goes back first.
        self.return_clients();

        if let Some(session) = &self.session {
            self.tmux(&["kill-session", "-t", session]);
        }

        // One that stays refuses connections, and the next prompt of this process replaces it.
        let _ = fs::remove_file(self.socket);
    }
}

fn accept(listener: &UnixListener, deadline: Instant) -> Option<UnixStream> {
    listener.set_nonblocking(true).ok()?;

    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).ok()?;

                return Some(stream);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
}
