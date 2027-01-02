//! What the launcher reads of its children: their sessions, screens and `status.md` files.

use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::files::held;
use crate::launcher::Launcher;
use crate::panel;
use crate::request::{Row, is_name};
use crate::screen::{Facts, agents_screen, dialog, screen_seen};
use crate::tmux::MAX_TMUX_OUTPUT;

const MAX_STATUS: usize = 8192;
const MAX_STATUS_LINES: usize = 64;
/// How long after its last change an `agents` file with an entry means that the child is busy.
pub(crate) const BUSY_FOR: Duration = Duration::from_secs(3600);

impl Launcher {
    /// Per session of the task: whether its tmux session exists, whether it waits on a
    /// host prompt, and the progress its `status.md` reports.
    pub(crate) fn snapshot(&self) -> Vec<Row> {
        self.sessions()
            .into_iter()
            .map(|session| {
                let running = self.running(&session);
                let prompt = self.prompting(&session);
                let screen = (running && !prompt)
                    .then(|| self.capture(&self.claude_pane(&session)?))
                    .flatten();
                let changed = self.screen_changed(&session, screen.as_deref());
                let out = self.out_dir(&session);
                let (packages, age) = progress(Path::new(&format!("{out}/status.md"))).unzip();
                let current = packages.as_ref().and_then(|packages| {
                    packages
                        .iter()
                        .find(|(_, state)| *state == "working")
                        .or_else(|| packages.iter().find(|(_, state)| *state != "done"))
                });
                let dialog = dialog(
                    Facts {
                        running,
                        prompt,
                        listed: packages.is_some(),
                    },
                    changed,
                    Instant::now(),
                    current.map(|(_, state)| *state),
                );
                let busy = (dialog && packages.is_some())
                    .then(|| busy(Path::new(&format!("{out}/agents"))))
                    .flatten();
                let view = running
                    && !prompt
                    && (agent_view(Path::new(&format!("{out}/view"))) == Some(true)
                        || screen.as_deref().is_some_and(agents_screen));

                Row {
                    slug: session,
                    session: if running { "running" } else { "exited" },
                    prompt,
                    dialog: dialog && busy.is_none(),
                    busy,
                    view,
                    package: current.map(|(name, _)| name.clone()),
                    state: current.map(|(_, state)| *state),
                    done: packages
                        .as_ref()
                        .map(|p| p.iter().filter(|(_, s)| *s == "done").count()),
                    total: packages.as_ref().map(Vec::len),
                    age,
                    packages: packages.unwrap_or_default(),
                }
            })
            .collect()
    }

    // The child's prompt helper holds this lock exclusively while its prompt waits or shows.
    pub(crate) fn prompting(&self, session: &str) -> bool {
        held(&host_prompt::session_wait_lock(&self.run, session))
    }

    pub(crate) fn running(&self, session: &str) -> bool {
        self.task_tmux(&["has-session", "-t", &format!("={session}")])
            .is_some()
    }

    /// The id of the pane Claude runs in, or of the active one in a session that does not name it.
    pub(crate) fn claude_pane(&self, session: &str) -> Option<String> {
        self.task_tmux(&[
            "display-message",
            "-p",
            "-t",
            &format!("={session}:"),
            "#{?@claude-pane,#{@claude-pane},#{pane_id}}",
        ])
        .map(|pane| pane.trim().to_owned())
        // tmux succeeds without the session too, and an empty target would be any pane.
        .filter(|pane| !pane.is_empty())
    }

    // The screen never leaves the launcher: the clock only hashes it and a nudge only matches it.
    pub(crate) fn capture(&self, pane: &str) -> Option<String> {
        self.task_tmux(&["capture-pane", "-p", "-t", pane])
            // A capture cut at the cap could end in a part of a line that reads as a whole one.
            .filter(|screen| screen.len() < MAX_TMUX_OUTPUT)
    }

    pub(crate) fn screen_changed(&self, session: &str, screen: Option<&str>) -> Option<Instant> {
        let hash = screen.map(|screen| {
            let mut hasher = DefaultHasher::new();

            screen.hash(&mut hasher);
            hasher.finish()
        });
        let mut screens = self
            .screens
            .lock()
            .expect("no thread panics holding the screens");

        screen_seen(&mut screens, session, hash, Instant::now())
    }
}

/// The packages a child's `status.md` lists and the whole seconds since it changed,
/// or `None` when it is missing or not a regular file.
pub(crate) fn progress(path: &Path) -> Option<(Vec<(String, &'static str)>, u64)> {
    let file = host_service::open_regular(path).ok()?;
    let age = age(&file)?;
    let packages = capped(file)?
        .split(|&b| b == b'\n')
        .take(MAX_STATUS_LINES)
        .filter_map(package_line)
        .map(|(name, state)| (name.to_owned(), state))
        .collect();

    Some((packages, age))
}

/// Whether the `agents` file at `path` has an entry, and the whole seconds since it changed,
/// or `None` when it is missing or not a regular file.
pub(crate) fn agents(path: &Path) -> Option<(bool, u64)> {
    // Read before the age, so a file replaced in between counts as just changed.
    let listed = !panel::agents(path).is_empty();

    Some((listed, age(&host_service::open_regular(path).ok()?)?))
}

/// Whether the `view` file at `path` says that an agent's transcript is open. `None`, when it
/// holds anything but exactly `main` or `agent`, also covers a file read while it is written.
pub(crate) fn agent_view(path: &Path) -> Option<bool> {
    match capped(host_service::open_regular(path).ok()?)?.as_slice() {
        b"main" => Some(false),
        b"agent" => Some(true),
        _ => None,
    }
}

fn busy(path: &Path) -> Option<u64> {
    agents(path)
        .filter(|&(listed, age)| listed && age < BUSY_FOR.as_secs())
        .map(|(_, age)| age)
}

// A modification time in the future reads as just changed.
fn age(file: &File) -> Option<u64> {
    let changed = file.metadata().ok()?.modified().ok()?;

    Some(changed.elapsed().unwrap_or_default().as_secs())
}

/// At most `MAX_STATUS` bytes of `file`; a longer file is cut after the last newline in them.
pub(crate) fn capped(file: File) -> Option<Vec<u8>> {
    let mut text = Vec::new();

    file.take(MAX_STATUS as u64 + 1)
        .read_to_end(&mut text)
        .ok()?;

    if text.len() > MAX_STATUS {
        text.truncate(
            text[..MAX_STATUS]
                .iter()
                .rposition(|&b| b == b'\n')
                .map_or(0, |i| i + 1),
        );
    }

    Some(text)
}

/// The package name and state of a `status.md` line `<package> | <state> | <commit>`, when
/// the name matches `[A-Za-z0-9][A-Za-z0-9._-]{0,31}` and the state is one of the four words.
fn package_line(line: &[u8]) -> Option<(&str, &'static str)> {
    let fields: Vec<&[u8]> = line.split(|&b| b == b'|').map(<[u8]>::trim_ascii).collect();
    let [name, state, _] = fields[..] else {
        return None;
    };
    let state = ["working", "waiting", "parked", "done"]
        .into_iter()
        .find(|word| word.as_bytes() == state)?;

    is_name(name, b"._-").then_some((str::from_utf8(name).ok()?, state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_lines_yield_only_checked_names_and_states() {
        for (line, expected) in [
            (&b"strip | working | abc123"[..], Some(("strip", "working"))),
            (b"  a.b_c-D9 |done|-  \r", Some(("a.b_c-D9", "done"))),
            (b"x | waiting | -", Some(("x", "waiting"))),
            (b"0 | parked | \x1b[2J", Some(("0", "parked"))),
            (
                &[b"a".repeat(32), b" | done | -".to_vec()].concat(),
                Some((&*"a".repeat(32), "done")),
            ),
            (&[b"a".repeat(33), b" | done | -".to_vec()].concat(), None),
            (b"-a | done | -", None),
            (b".a | done | -", None),
            (b"_a | done | -", None),
            (b"a b | done | -", None),
            (b"a\x1b | done | -", None),
            (b"a\xff | done | -", None),
            (b" | done | -", None),
            (b"a | Done | -", None),
            (b"a | finished | -", None),
            (b"a | done", None),
            (b"a | done | - | x", None),
            (b"updated: 2026-12-11T10:00:00Z", None),
            (b"", None),
        ] {
            assert_eq!(
                package_line(line),
                expected,
                "{}",
                String::from_utf8_lossy(line)
            );
        }
    }
}
