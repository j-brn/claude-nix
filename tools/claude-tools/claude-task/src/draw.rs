//! The meta session's strip and panel, which the launcher redraws on a timer and on F12.

use std::ffi::OsStr;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use std::{io, thread};

use nix::sys::prctl::set_pdeathsig;
use nix::sys::signal::Signal;

use crate::files::replace_as;
use crate::launcher::Launcher;
use crate::panel;
use crate::request::Row;
use crate::screen::{Viewed, next_view, strip_line, word};
use crate::tmux::{MAX_TMUX_OUTPUT, TMUX_TIMEOUT, run_socket, tmux_output};

const VIEW_ATTACH: Duration = Duration::from_millis(500);
// The meta session's F12 binding signals this tmux channel after it switched the view.
const DRAW_CHANNEL: &str = "claude-task-draw";

impl Launcher {
    /// What the meta session's view window, its window 1, shows, and the height of the panel
    /// pane, which `@panel` names in the session of the Claude pane `pane`, when there is one.
    fn viewed(&self, pane: &OsStr) -> (Viewed, Option<usize>) {
        let output = |command: &mut Command| tmux_output(command, MAX_TMUX_OUTPUT);
        let Some(panes) = output(
            Command::new(&self.tmux)
                .args(["list-panes", "-s", "-t"])
                .arg(pane)
                .args([
                    "-F",
                    "#{window_index} #{==:#{pane_id},#{@panel}} #{pane_height} #{?pane_dead,,#{pane_pid}}",
                ]),
        ) else {
            return (Viewed::Unknown, None);
        };
        let panes: Vec<Vec<&str>> = panes
            .lines()
            .map(|line| line.split(' ').collect())
            .collect();
        let height = panes.iter().find_map(|fields| match fields[..] {
            ["0", "1", height, _] => height.parse().ok(),
            _ => None,
        });

        // Without window 1 no view is open, so the task server is not asked.
        let Some(pid) = panes.iter().find_map(|fields| match fields[..] {
            ["1", _, _, pid] => Some(pid),
            _ => None,
        }) else {
            return (Viewed::Meta, height);
        };

        if pid.is_empty() {
            return (Viewed::Unknown, height);
        }

        // F12 signals a redraw right after it opens the window, before its client has attached.
        let deadline = Instant::now() + VIEW_ATTACH;
        let session = loop {
            // `view` execs the tmux client in its window, so the client's pid is that pane's
            // pid; a client attached from another terminal matches no pane of the meta session.
            let session = output(
                Command::new(&self.tmux)
                    .arg("-S")
                    .arg(run_socket(&self.run))
                    .args(["list-clients", "-F", "#{client_pid} #{session_name}"]),
            )
            .and_then(|clients| {
                clients.lines().find_map(|line| {
                    line.split_once(' ')
                        .filter(|(client, _)| *client == pid)
                        .map(|(_, session)| session.to_owned())
                })
            });

            if session.is_some() || Instant::now() > deadline {
                break session;
            }

            thread::sleep(Duration::from_millis(50));
        };

        let viewed = match session {
            Some(session) if self.sessions().contains(&session) => Viewed::Session(session),
            Some(_) => Viewed::Prompt,
            None => Viewed::Unknown,
        };

        (viewed, height)
    }

    /// The panel's tree: the rows of `snapshot` with the titles of the task's `packages`, the
    /// running sessions' agents and the sessions' open decisions.
    fn panel(
        &self,
        viewed: &Viewed,
        named: Option<(&str, &str)>,
        rows: &[Row],
        height: Option<usize>,
    ) -> String {
        let task_dir = self.task_path("");
        let titles = panel::titles(Path::new(&format!("{task_dir}/packages")));
        let spent = self.spent();
        let mut names: Vec<&str> = rows.iter().map(|row| row.slug.as_str()).collect();

        for title in &titles {
            if !names.contains(&title.session.as_str()) {
                names.push(&title.session);
            }
        }

        let sessions: Vec<panel::Session> = names
            .into_iter()
            .map(|name| {
                let row = rows.iter().find(|row| row.slug == name);
                let out = self.out_dir(name);
                let launched = spent.iter().any(|session| session == name);

                panel::Session {
                    name,
                    marked: matches!(viewed, Viewed::Session(session) if session == name),
                    word: row.filter(|_| launched).map_or("not launched", word),
                    counts: row.and_then(|row| row.done.zip(row.total)),
                    packages: row.map_or(&[], |row| &row.packages),
                    agents: if row.is_some_and(|row| row.session == "running") {
                        panel::agents(Path::new(&format!("{out}/agents")))
                    } else {
                        Vec::new()
                    },
                    open: panel::open_decisions(
                        Path::new(&out),
                        Path::new(&format!("{task_dir}/repos/{name}/in")),
                    ),
                }
            })
            .collect();

        panel::tree(
            *viewed == Viewed::Meta,
            named,
            &panel::agents(Path::new(&format!("{task_dir}/agents"))),
            &sessions,
            &titles,
            height,
        )
    }

    pub(crate) fn draw(&self, pane: &OsStr, signals: &Receiver<()>) {
        let last = self
            .strip
            .as_ref()
            .expect("the strip thread runs only with a strip");

        loop {
            let rows = self.snapshot();
            let (viewed, height) = self.viewed(pane);
            let next = next_view(&viewed, &rows).to_owned();
            let name = self.given_name();
            let named = name.as_deref().map(|name| (name, self.task.as_str()));
            let line = strip_line(&viewed, &rows, named);

            *last.lock().expect("no thread panics holding the strip") = rows.clone();

            for (option, value) in [("@next", next.as_str()), ("@children", &line)] {
                let mut tmux = Command::new(&self.tmux);

                tmux.args(["set-option", "-t"])
                    .arg(pane)
                    .args([option, value])
                    .stderr(Stdio::null());
                let _ = host_service::wait(&mut tmux, Instant::now() + TMUX_TIMEOUT, 0);
            }

            // The panel's directory scans come after the strip, so F12 is answered first.
            // The panel's last row is its hint.
            let panel = self.panel(
                &viewed,
                named,
                &rows,
                height.map(|h| if h > 1 { h - 1 } else { h }),
            );

            // The panel shows the file's last text until a later draw can write it.
            let _ = replace_as(
                &self.run.join(".panel"),
                &self.run.join("panel"),
                panel.as_bytes(),
            );

            match signals.recv_timeout(self.draw_interval) {
                Err(RecvTimeoutError::Disconnected) => thread::sleep(self.draw_interval),
                // Signals that came during this draw are answered by the next one.
                _ => while signals.try_recv().is_ok() {},
            }
        }
    }

    // tmux keeps a signal that comes while no one waits, so a press during a draw is not lost.
    // When the tmux server exits, tmux wakes the waiter once and then refuses the next wait.
    pub(crate) fn redraws(&self, wake: &Sender<()>) {
        loop {
            let mut wait = Command::new(&self.tmux);

            wait.args(["wait-for", DRAW_CHANNEL])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            // SAFETY: the closure runs between fork and exec and only calls close_range and prctl.
            unsafe {
                wait.pre_exec(|| {
                    host_service::close_inherited();
                    set_pdeathsig(Signal::SIGTERM).map_err(io::Error::from)
                });
            }

            if !wait.status().is_ok_and(|status| status.success()) || wake.send(()).is_err() {
                return;
            }
        }
    }
}
