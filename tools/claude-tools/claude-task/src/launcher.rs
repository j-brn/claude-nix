//! The state of a task's launcher: what it was started with, and the sessions it knows.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use std::{fs, io};

use host_prompt::Prompt;
use host_service::task;

use crate::launch::Grants;
use crate::record::Inherited;
use crate::request::Row;
use crate::resolve::Repo;
use crate::tmux::{MAX_TMUX_OUTPUT, run_socket, tmux_output};

pub(crate) fn repo_slug(session: &str) -> &str {
    session.split_once('+').map_or(session, |(slug, _)| slug)
}

pub(crate) struct Launcher {
    pub(crate) task: String,
    pub(crate) repos: Mutex<Vec<Repo>>,
    pub(crate) discovery: bool,
    pub(crate) root: String,
    pub(crate) home: PathBuf,
    pub(crate) claude_json: PathBuf,
    pub(crate) projects: PathBuf,
    pub(crate) run: PathBuf,
    pub(crate) tmux: PathBuf,
    pub(crate) child_tmux_conf: PathBuf,
    pub(crate) systemctl: PathBuf,
    pub(crate) claude: String,
    pub(crate) claude_task: PathBuf,
    pub(crate) start_timeout: Duration,
    pub(crate) draw_interval: Duration,
    pub(crate) inherited: Inherited,
    pub(crate) prompt: Prompt,
    pub(crate) strip: Option<Mutex<Vec<Row>>>,
    pub(crate) screens: Mutex<HashMap<String, (u64, Instant)>>,
    pub(crate) nudges: Mutex<HashMap<String, Instant>>,
    pub(crate) grants: Mutex<Grants>,
}

impl Launcher {
    pub(crate) fn task_path(&self, suffix: &str) -> String {
        format!("{}/{}{suffix}", self.root, self.task)
    }

    // Read at each use, so a rename on the host shows at the next prompt.
    pub(crate) fn given_name(&self) -> Option<String> {
        if !task::is_generated(self.task.as_bytes()) {
            return None;
        }

        task::name_of(Path::new(&self.root), &self.task).unwrap_or_else(|e| {
            self.note("error", &format!("{}: {e}", self.root));
            None
        })
    }

    pub(crate) fn out_dir(&self, session: &str) -> String {
        self.task_path(&format!(".out/{session}"))
    }

    /// Per member its main session, then its line sessions in the order `.state/used`
    /// first names them.
    pub(crate) fn sessions(&self) -> Vec<String> {
        let spent = self.spent();
        let mut sessions = Vec::new();

        for repo in self.members().iter() {
            sessions.push(repo.slug.clone());

            for session in &spent {
                if repo_slug(session) == repo.slug && !sessions.contains(session) {
                    sessions.push(session.clone());
                }
            }
        }

        sessions
    }

    /// The sessions `.state/used` names a spent brief of, in its order.
    pub(crate) fn spent(&self) -> Vec<String> {
        fs::read_to_string(self.task_path(".state/used"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.split_once('/'))
            .filter(|(session, _)| task::is_session(session.as_bytes()))
            .map(|(session, _)| session.into())
            .collect()
    }

    /// The task, this or another, in which `dir` is the out directory of a session of a
    /// repository with `slug`.
    pub(crate) fn session_task<'a>(&self, dir: &'a str, slug: &str) -> Option<&'a str> {
        let (name, session) = dir
            .strip_prefix(&self.root)?
            .strip_prefix('/')?
            .split_once(".out/")?;

        (task::is_name(name.as_bytes())
            && task::is_session(session.as_bytes())
            && repo_slug(session) == slug)
            .then_some(name)
    }

    pub(crate) fn members(&self) -> MutexGuard<'_, Vec<Repo>> {
        self.repos
            .lock()
            .expect("no request panics while holding the member list")
    }

    /// The output of a tmux command on the task's server, when it succeeds in time.
    pub(crate) fn task_tmux(&self, args: &[&str]) -> Option<String> {
        tmux_output(
            Command::new(&self.tmux)
                .arg("-S")
                .arg(run_socket(&self.run))
                .args(args),
            MAX_TMUX_OUTPUT,
        )
    }

    pub(crate) fn note(&self, kind: &str, detail: &str) {
        // A closed journal pipe must not take the launcher down with it.
        let _ = writeln!(io::stdout().lock(), "{} {kind} {detail}", self.task);
    }
}
