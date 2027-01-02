//! The nudge of a child that sits idle at its prompt while a package of it is `working`.

use std::path::Path;
use std::time::{Duration, Instant};
use std::{fs, thread};

use host_service::json_string;

use crate::launcher::Launcher;
use crate::panel;
use crate::request::Reply;
use crate::screen::{DIALOG_AFTER, NUDGE, agents_screen, nudge_landed};
use crate::status::{BUSY_FOR, agent_view, agents, progress};

const NUDGE_BUFFER: &str = "claude-nudge";
const STALLED_AFTER: Duration = Duration::from_secs(600);
const NUDGE_EVERY: Duration = Duration::from_secs(600);
const NUDGE_WAIT: Duration = Duration::from_secs(2);
const NUDGE_POLL: Duration = Duration::from_millis(100);

impl Launcher {
    /// Pastes `NUDGE` into the pane of a child that sits idle at its prompt and presses Enter
    /// once the screen shows it there; a refusal gives the first check that failed.
    pub(crate) fn nudge(&self, session: &str) -> Reply {
        match self.try_nudge(session) {
            Ok(()) => {
                self.note("nudged", &format!("session={}", json_string(session)));
                Reply {
                    started: vec![session.into()],
                    refused: Vec::new(),
                }
            }
            Err(reason) => {
                self.note(
                    "refused",
                    &format!(
                        "session={} reason={}",
                        json_string(session),
                        json_string(reason)
                    ),
                );
                Reply::refusing([session], reason)
            }
        }
    }

    fn try_nudge(&self, session: &str) -> Result<(), &'static str> {
        let (pane, before) = self.idle_screen(session)?;

        self.paste_nudge(session, &pane, &before)
    }

    /// Claude's pane and the screen of a child that may be nudged, or the first check that failed.
    fn idle_screen(&self, session: &str) -> Result<(String, String), &'static str> {
        if !self.sessions().iter().any(|known| known == session) {
            return Err("not a session of this task");
        }
        if !self.running(session) {
            return Err("not running");
        }
        if self.prompting(session) {
            return Err("waits on a host prompt");
        }

        let out = self.out_dir(session);
        let inbox = self.task_path(&format!("/repos/{session}/in"));
        let Some((packages, age)) = progress(Path::new(&format!("{out}/status.md"))) else {
            return Err("no status.md");
        };
        let quiet = agents(Path::new(&format!("{out}/agents"))).is_some_and(|(listed, age)| {
            let limit = if listed { BUSY_FOR } else { STALLED_AFTER };

            age >= limit.as_secs()
        });

        if !packages.iter().any(|(_, state)| *state == "working")
            || age < STALLED_AFTER.as_secs()
            || !quiet
        {
            return Err("not stalled");
        }
        if !panel::open_decisions(Path::new(&out), Path::new(&inbox)).is_empty() {
            return Err("has an open decision");
        }
        if fs::symlink_metadata(format!("{inbox}/stop.md")).is_ok() {
            return Err("stop requested");
        }

        let pane = self.claude_pane(session).ok_or("not running")?;

        // The copy-mode key table is unbound, so Enter would be dropped there.
        if self
            .task_tmux(&["display-message", "-p", "-t", &pane, "#{pane_in_mode}"])
            .is_none_or(|mode| mode.trim() != "0")
        {
            return Err("pane in copy mode");
        }

        let before = self.capture(&pane);
        let still = self
            .screen_changed(session, before.as_deref())
            .is_some_and(|changed| changed.elapsed() >= DIALOG_AFTER);

        self.main_view(session, before.as_deref().unwrap_or_default())?;

        let Some(before) = before.filter(|_| still) else {
            return Err("screen changed recently");
        };
        if self
            .nudges
            .lock()
            .expect("no request panics holding the nudges")
            .get(session)
            .is_some_and(|last| last.elapsed() < NUDGE_EVERY)
        {
            return Err("nudged recently");
        }

        Ok((pane, before))
    }

    /// Refuses a child whose `screen` or `view` file does not say that its input is the main one.
    fn main_view(&self, session: &str, screen: &str) -> Result<(), &'static str> {
        if agents_screen(screen) {
            return Err("agents screen open");
        }

        match agent_view(Path::new(&format!("{}/view", self.out_dir(session)))) {
            Some(false) => Ok(()),
            Some(true) => Err("agent view open"),
            None => Err("agent view unknown"),
        }
    }

    fn paste_nudge(&self, session: &str, pane: &str, before: &str) -> Result<(), &'static str> {
        if self
            .task_tmux(&["set-buffer", "-b", NUDGE_BUFFER, NUDGE])
            .is_none()
        {
            return Err("no idle prompt");
        }

        self.capture(pane)
            .ok_or("no idle prompt")
            .and_then(|screen| self.main_view(session, &screen))
            .and_then(|()| {
                self.nudges
                    .lock()
                    .expect("no request panics holding the nudges")
                    .insert(session.into(), Instant::now());
                self.task_tmux(&["paste-buffer", "-p", "-d", "-b", NUDGE_BUFFER, "-t", pane])
                    .ok_or("no idle prompt")
            })
            .inspect_err(|_| {
                let _ = self.task_tmux(&["delete-buffer", "-b", NUDGE_BUFFER]);
            })?;

        let deadline = Instant::now() + NUDGE_WAIT;

        // The application needs a render cycle before the pasted text shows.
        loop {
            let after = self.capture(pane).unwrap_or_default();

            self.main_view(session, &after)?;

            // A capture can outlast the window, and a late match gets no Enter.
            if Instant::now() > deadline {
                return Err("no idle prompt");
            }
            if nudge_landed(before, &after) {
                break;
            }
            thread::sleep(NUDGE_POLL);
        }

        self.task_tmux(&["send-keys", "-t", pane, "Enter"])
            .map(drop)
            .ok_or("no idle prompt")
    }
}
