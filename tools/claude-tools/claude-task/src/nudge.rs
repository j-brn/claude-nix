//! The nudge of a child that sits idle at its prompt while a package of it is `working`.

use std::path::Path;
use std::time::{Duration, Instant};
use std::{fs, thread};

use host_service::json_string;

use crate::launcher::Launcher;
use crate::panel;
use crate::request::Reply;
use crate::screen::{DIALOG_AFTER, NUDGE, nudge_landed};
use crate::status::progress;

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
        let before = self.idle_screen(session)?;

        self.paste_nudge(session, &before)
    }

    /// The screen of a child that may be nudged, or the first check that failed.
    fn idle_screen(&self, session: &str) -> Result<String, &'static str> {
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
        let agents_age = fs::symlink_metadata(format!("{out}/agents"))
            .and_then(|meta| meta.modified())
            .ok()
            .map(|time| time.elapsed().unwrap_or_default());

        if !packages.iter().any(|(_, state)| *state == "working")
            || age < STALLED_AFTER.as_secs()
            || agents_age.is_none_or(|age| age < STALLED_AFTER)
        {
            return Err("not stalled");
        }
        if !panel::open_decisions(Path::new(&out), Path::new(&inbox)).is_empty() {
            return Err("has an open decision");
        }
        if fs::symlink_metadata(format!("{inbox}/stop.md")).is_ok() {
            return Err("stop requested");
        }

        // The copy-mode key table is unbound, so Enter would be dropped there.
        if self
            .task_tmux(&[
                "display-message",
                "-p",
                "-t",
                &format!("={session}:"),
                "#{pane_in_mode}",
            ])
            .is_none_or(|mode| mode.trim() != "0")
        {
            return Err("pane in copy mode");
        }

        let before = self.capture(session);
        let still = self
            .screen_changed(session, before.as_deref())
            .is_some_and(|changed| changed.elapsed() >= DIALOG_AFTER);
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

        Ok(before)
    }

    fn paste_nudge(&self, session: &str, before: &str) -> Result<(), &'static str> {
        let target = format!("={session}:");

        if self
            .task_tmux(&["set-buffer", "-b", NUDGE_BUFFER, NUDGE])
            .is_none()
        {
            return Err("no idle prompt");
        }

        self.nudges
            .lock()
            .expect("no request panics holding the nudges")
            .insert(session.into(), Instant::now());

        if self
            .task_tmux(&[
                "paste-buffer",
                "-p",
                "-d",
                "-b",
                NUDGE_BUFFER,
                "-t",
                &target,
            ])
            .is_none()
        {
            let _ = self.task_tmux(&["delete-buffer", "-b", NUDGE_BUFFER]);
            return Err("no idle prompt");
        }

        let deadline = Instant::now() + NUDGE_WAIT;

        // The application needs a render cycle before the pasted text shows.
        loop {
            let landed = self
                .capture(session)
                .is_some_and(|after| nudge_landed(before, &after));

            // A capture can outlast the window, and a late match gets no Enter.
            if Instant::now() > deadline {
                return Err("no idle prompt");
            }
            if landed {
                break;
            }
            thread::sleep(NUDGE_POLL);
        }

        self.task_tmux(&["send-keys", "-t", &target, "Enter"])
            .map(drop)
            .ok_or("no idle prompt")
    }
}
