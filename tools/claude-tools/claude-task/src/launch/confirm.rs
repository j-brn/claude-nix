//! The user's confirmation of a launch on the host, and what the launcher records after it.

use std::io;
use std::os::unix::net::UnixStream;
use std::path::Path;

use host_prompt::Answer;
use host_service::{gone, json_string};

use super::checks::Launch;
use crate::files::{append, user_dir};
use crate::launcher::{Launcher, repo_slug};
use crate::list::task_name;
use crate::picker::printable;
use crate::record::Inherited;
use crate::resolve::Repo;
use crate::trust::{folder_trust, record_trust};

pub(super) const OPTIONS: [&str; 2] = ["--title=Claude meta orchestrator", "--width=760"];
pub(super) const SHARED: &str = "Sessions of one repository share its checkout and git data, so each\n\
     can change the work of the others.\n";
pub(super) const REVOKED: &str = "cancelled by a revoke";
const NO_TERMINAL: &str = "undecided, no terminal could answer the prompt in time";

impl Launcher {
    pub(super) fn confirm(
        &self,
        conn: &UnixStream,
        launches: &[Launch],
        revokes: u64,
    ) -> Vec<Result<(), &'static str>> {
        let n = launches.len();
        let picked = match self.pick(conn, launches, revokes) {
            Ok(picked) => picked,
            Err(reason) => {
                let all: Vec<&Launch> = launches.iter().collect();

                return vec![self.decided(&all, Err(reason)); n];
            }
        };
        let checked: Vec<&Launch> = launches
            .iter()
            .zip(&picked)
            .filter_map(|(launch, &on)| on.then_some(launch))
            .collect();

        if checked.is_empty() {
            return vec![Err("deselected"); n];
        }

        let decision = self.decided(&checked, self.ask(conn, &checked, revokes));

        picked
            .into_iter()
            .map(|on| if on { decision } else { Err("deselected") })
            .collect()
    }

    /// Asks which of `launches` to start.
    fn pick(
        &self,
        conn: &UnixStream,
        launches: &[Launch],
        revokes: u64,
    ) -> Result<Vec<bool>, &'static str> {
        let members = self.members().clone();
        let sessions = self.sessions();
        let name = self.given_name();
        let text = launch_text(
            launches,
            &members,
            &sessions,
            Path::new(&self.root),
            &self.task,
            name.as_deref(),
            self.inherited.has_gpu(),
        );
        let names: Vec<String> = launches.iter().map(Launch::name).collect();
        let briefs: Vec<String> = launches
            .iter()
            .map(|launch| with_preset(launch.brief_name, launch, &self.inherited))
            .collect();
        // The brief name, not its path, so a name that zenity would read as an option is denied.
        let rows: Vec<[&str; 3]> = launches
            .iter()
            .zip(names.iter().zip(&briefs))
            .map(|(launch, (name, brief))| {
                [
                    name.as_str(),
                    if launch.new { "new" } else { "" },
                    brief.as_str(),
                ]
            })
            .collect();

        let picked = self
            .prompt
            .pick(&OPTIONS, &text, &rows, &|| self.waits(conn, revokes))
            .map_err(|answer| self.refusal(conn, revokes, answer))?;

        if self.is_revoked(revokes) {
            return Err(REVOKED);
        }

        Ok(picked)
    }

    /// Asks whether to start the `checked` launches, shown with their briefs.
    fn ask(
        &self,
        conn: &UnixStream,
        checked: &[&Launch],
        revokes: u64,
    ) -> Result<(), &'static str> {
        let k = checked.len();
        let list: String = checked
            .iter()
            .map(|launch| {
                let brief = with_preset(&launch.brief_path, launch, &self.inherited);

                format!("\n  {}    {brief}", launch.name())
            })
            .collect();
        let text = format!(
            "Start {k} child session{s} of meta orchestrator {label}?\n{list}",
            label = label(&self.task, self.given_name().as_deref()),
            s = if k == 1 { "" } else { "s" },
        );

        match self
            .prompt
            .ask(&OPTIONS, &text, &|| self.waits(conn, revokes))
        {
            Answer::Allowed if self.waits(conn, revokes) => Ok(()),
            answer => Err(self.refusal(conn, revokes, answer)),
        }
    }

    /// Whether an answer still counts: the client has not left, and no revoke came after the first
    /// `revokes`.
    pub(super) fn waits(&self, conn: &UnixStream, revokes: u64) -> bool {
        !gone(conn) && !self.is_revoked(revokes)
    }

    /// Why `answer` starts or approves nothing; a yes does not once nobody [waits](Self::waits).
    pub(super) fn refusal(&self, conn: &UnixStream, revokes: u64, answer: Answer) -> &'static str {
        match answer {
            _ if self.is_revoked(revokes) => REVOKED,
            Answer::Allowed | Answer::Refused if gone(conn) => "client left during the prompt",
            Answer::Refused => "busy",
            Answer::NoTerminal => NO_TERMINAL,
            Answer::Allowed | Answer::Denied | Answer::Extra => "denied",
        }
    }

    fn decided(
        &self,
        launches: &[&Launch],
        decision: Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let repos: Vec<String> = launches.iter().map(|launch| launch.name()).collect();
        let repos = json_string(&repos.join(" "));

        match decision {
            Ok(()) => self.note("allowed", &format!("repos={repos}")),
            Err(reason) => self.note(
                "denied",
                &format!("reason={} repos={repos}", json_string(reason)),
            ),
        }

        decision
    }

    pub(super) fn admit(&self, launches: &[Launch]) -> Result<(), &'static str> {
        let mut new: Vec<&Repo> = Vec::new();

        for launch in launches.iter().filter(|launch| launch.new) {
            if !new.iter().any(|repo| repo.path == launch.repo.path) {
                new.push(&launch.repo);
            }
        }

        let line_outs: Vec<String> = launches
            .iter()
            .filter(|launch| launch.line.is_some())
            .map(|launch| self.out_dir(&launch.session()))
            .collect();

        if new.is_empty() && line_outs.is_empty() {
            return Ok(());
        }

        for out in new
            .iter()
            .map(|repo| self.out_dir(&repo.slug))
            .chain(line_outs.iter().cloned())
        {
            if let Err(e) = user_dir(Path::new(&out)) {
                self.note("error", &format!("{out}: {e}"));
                return Err("out directory unusable");
            }
        }

        if !new.is_empty() {
            let lines: String = new.iter().map(|repo| format!("{}\n", repo.path)).collect();

            if let Err(e) = append(&self.task_path(".state/repos"), &lines) {
                self.note("error", &format!("members: {e}"));
                return Err("could not record the members");
            }

            self.members().extend(new.iter().copied().cloned());

            for repo in &new {
                self.note("member", &format!("repo={}", json_string(&repo.path)));
            }
        }

        let paths = new
            .iter()
            .flat_map(|repo| [repo.path.clone(), self.out_dir(&repo.slug)])
            .chain(line_outs)
            .collect();
        let untrusted = folder_trust(&self.claude_json, paths);

        if !untrusted.is_empty()
            && let Err(e) = record_trust(&self.claude_json, &untrusted)
        {
            self.note("error", &format!("folder trust: {e}"));
        }

        Ok(())
    }

    pub(super) fn spend(&self, launches: &[Launch]) -> io::Result<()> {
        let lines: String = launches
            .iter()
            .map(|launch| format!("{}/{}\n", launch.session(), launch.brief_name))
            .collect();

        append(&self.task_path(".state/used"), &lines)
    }
}

/// `brief` with the preset, and so the provider, the session of `launch` gets.
fn with_preset(brief: &str, launch: &Launch, inherited: &Inherited) -> String {
    format!("{brief} (preset {})", inherited.preset(launch.preset))
}

fn launch_text(
    launches: &[Launch],
    members: &[Repo],
    sessions: &[String],
    root: &Path,
    task: &str,
    name: Option<&str>,
    gpu: bool,
) -> String {
    let n = launches.len();
    let mut repos: Vec<&Launch> = Vec::new();

    for launch in launches {
        if !repos
            .iter()
            .any(|other| other.repo.path == launch.repo.path)
        {
            repos.push(launch);
        }
    }

    let new = new_text(
        repos.iter().filter(|launch| launch.new).count(),
        repos.len(),
    );
    let shared = shared_text(launches, &repos, sessions, root);
    let jobs = jobs_text(&repos);

    format!(
        "Meta orchestrator {label} asks to start {n} child session{s}.\n\
         {rights}\
         {new}\
         {shared}\
         {jobs}\
         {readable}",
        label = label(task, name),
        rights = rights_text(gpu),
        readable = readable_text(
            members.iter().map(|repo| repo.path.clone()),
            name.unwrap_or(task)
        ),
        s = if n == 1 { "" } else { "s" },
    )
}

/// The paragraph on what each child may do.
pub(super) fn rights_text(gpu: bool) -> String {
    format!(
        "Each runs unattended in auto mode with {gpu}no host-run. Unless the\n\
         SSH agent is off, your key signs commits unasked. A push or login that is\n\
         not approved ahead asks, or is refused under /away.\n\
         \n",
        gpu = if gpu { "the GPU and " } else { "" },
    )
}

/// The paragraph on the `new` ones of `count` repositories, empty without any.
pub(super) fn new_text(new: usize, count: usize) -> String {
    if new == 0 {
        return String::new();
    }

    format!(
        "{new} of {count} repositories are new to the task. Starting one records folder\n\
         trust for it in ~/.claude.json and lets every later child of the task\n\
         read it, untracked files included.\n\
         \n"
    )
}

/// The paragraphs on what each child of `task` can read, with the `paths` of its members, and how
/// to look at one.
pub(super) fn readable_text(paths: impl Iterator<Item = String>, task: &str) -> String {
    let mut named: String = paths.map(|path| format!("  {path}\n")).collect();

    if named.is_empty() {
        named = "  none yet\n".into();
    }

    format!(
        "Each child can read every other repository of the task, untracked\n\
         files included:\n\
         {named}\n\
         Look at one with claude-attach {task} <slug>."
    )
}

/// The note on shared git data, with the other tasks that have a session in each of `repos`.
fn shared_text(launches: &[Launch], repos: &[&Launch], sessions: &[String], root: &Path) -> String {
    let others: String = repos
        .iter()
        .filter(|launch| !launch.running.tasks.is_empty())
        .map(|launch| {
            let tasks: Vec<String> = launch
                .running
                .tasks
                .iter()
                .map(|id| {
                    let name = task_name(root, id);

                    label(id, name.as_deref())
                })
                .collect();

            format!(
                "  {}: sessions of other tasks: {}\n",
                launch.repo.path,
                tasks.join(", ")
            )
        })
        .collect();
    let shared = !others.is_empty()
        || launches.iter().any(|launch| {
            launch.line.is_some()
                || sessions.iter().any(|session| {
                    *session != launch.repo.slug && repo_slug(session) == launch.repo.slug
                })
        });

    if !shared {
        return String::new();
    }

    format!("{SHARED}{others}\n")
}

fn jobs_text(repos: &[&Launch]) -> String {
    let jobs: String = repos
        .iter()
        .flat_map(|launch| {
            launch
                .running
                .jobs
                .iter()
                .map(|job| format!("  {}: {}\n", launch.repo.path, printable(&job.name)))
        })
        .collect();

    if jobs.is_empty() {
        return jobs;
    }

    format!(
        "These jobs run on beside the sessions, and each can change the files\n\
         of its repository:\n\
         {jobs}\n"
    )
}

pub(super) fn label(task: &str, name: Option<&str>) -> String {
    match name {
        Some(name) => format!("\"{name}\" ({task})"),
        None => format!("\"{task}\""),
    }
}
