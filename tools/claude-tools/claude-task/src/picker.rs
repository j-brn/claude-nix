//! The numbered list of running sessions and of jobs, from which the user picks one to attach to or
//! to follow.

use std::io::{self, BufRead, IsTerminal, Write};
use std::os::fd::AsFd;
use std::path::Path;

use host_prompt::MARK;
use host_service::{job, json_string, task};

use crate::config::Config;
use crate::files::env_dir;
use crate::follow::follow;
use crate::jobs::{Job, with_states};
use crate::sessions::{Session, keep_matching, running};
use crate::tmux::{attach, attach_only};

const MAX_SHOWN: usize = 48;
const SYSTEMCTL: &str = "systemctl";

/// What the list shows.
struct Found {
    sessions: Vec<Session>,
    jobs: Vec<Job>,
    /// Who did not answer.
    silent: Vec<String>,
}

/// An entry of the list.
enum Entry<'a> {
    Session(&'a Session),
    Job(&'a Job),
}

impl Found {
    fn is_empty(&self) -> bool {
        self.sessions.is_empty() && self.jobs.is_empty()
    }

    // The entry with `number` in the list, which counts the jobs on after the sessions.
    fn entry(&self, number: usize) -> Option<Entry<'_>> {
        let index = number.checked_sub(1)?;

        match index.checked_sub(self.sessions.len()) {
            None => self.sessions.get(index).map(Entry::Session),
            Some(index) => self.jobs.get(index).map(Entry::Job),
        }
    }

    // The entry a word opens at once: the only one that runs, or else the only one. Beside one that
    // runs, jobs that have ended do not count, or each would hide it from its word for as long as its
    // log is kept. Without an answer from systemctl nobody knows which of the jobs run.
    fn only(&self) -> Option<Entry<'_>> {
        if self.silent.iter().any(|name| name == SYSTEMCTL) {
            return None;
        }

        let jobs = self.jobs.iter().filter(|job| job.state.runs());
        let mut running = self
            .sessions
            .iter()
            .map(Entry::Session)
            .chain(jobs.map(Entry::Job));

        match (running.next(), running.next(), &self.jobs[..]) {
            (Some(entry), None, _) => Some(entry),
            (None, _, [job]) => Some(Entry::Job(job)),
            _ => None,
        }
    }

    fn text(&self, width: usize) -> String {
        let width = if width == 0 { usize::MAX } else { width };

        rows(&self.sessions, width)
            + &job_rows(&self.jobs, self.sessions.len() + 1, width)
            + &unanswered(&self.silent)
    }
}

/// Opens the one session or job `word` names, or lists those it names, all without it, and opens
/// those the user picks until they quit: attaches to a session, follows the log of a job. Without a
/// terminal on stdin it only lists.
pub(crate) fn pick(config: &Config, word: Option<&str>) -> Result<(), String> {
    let home = env_dir("HOME")?;
    let runtime = env_dir("XDG_RUNTIME_DIR")?;
    let tmux = &config.tmux;
    let find = || find(config, &home, &runtime, word);
    let follow = |job: &Job| follow_job(&home, &config.systemctl, job);
    let interactive = io::stdin().is_terminal();
    let mut found = find();
    let mut note = None;

    if let Some(word) = word {
        if found.is_empty() {
            print!("{}", unanswered(&found.silent));
            return Err(format!(
                "no running session and no job matches {}",
                json_string(word)
            ));
        }

        match found.only().filter(|_| interactive) {
            Some(Entry::Session(session)) => {
                return attach_only(tmux, &session.socket, &session.target());
            }
            Some(Entry::Job(job)) => {
                if let Some(note) = follow(job) {
                    println!("{note}");
                }
                return Ok(());
            }
            None => {}
        }
    }

    loop {
        let (width, _) = host_service::window_size(io::stdout().as_fd());

        print!("{}", found.text(width.into()));

        if let Some(note) = note.take() {
            println!("{note}");
        }
        if found.is_empty() && found.silent.is_empty() {
            println!("No {}session is running.", word.map_or("", |_| "matching "));
        }
        if found.is_empty() || !interactive {
            return Ok(());
        }

        let choice = ask().map_err(|e| format!("terminal: {e}"))?;

        if matches!(choice.as_str(), "" | "q") {
            return Ok(());
        }

        (found, note) = match choice.parse().ok().and_then(|number| found.entry(number)) {
            Some(Entry::Session(session)) => visit(tmux, session, find)?,
            Some(Entry::Job(job)) => {
                let note = follow(job);

                (find(), note)
            }
            None => (find(), Some("That is no number in the list.".into())),
        };
    }
}

fn find(config: &Config, home: &Path, runtime: &Path, word: Option<&str>) -> Found {
    let root = home.join(task::ROOT);
    let (mut sessions, mut silent) = running(&config.tmux, runtime, &root);
    let mut records = job::records(home).unwrap_or_else(|_| {
        silent.push(format!("~/{}", job::ROOT));
        Vec::new()
    });

    if let Some(word) = word {
        let id = task::resolve(&root, word).ok();

        keep_matching(home, &mut sessions, &mut records, word, id.as_deref());
    }

    let (jobs, answered) = with_states(home, &config.systemctl, records);

    if !answered {
        silent.push(SYSTEMCTL.into());
    }

    Found {
        sessions,
        jobs,
        silent,
    }
}

// Follows the log of `job` and returns a note unless the user left it.
fn follow_job(home: &Path, systemctl: &Path, job: &Job) -> Option<String> {
    let name = printable(&job.record.name);

    println!("Log of job {name} (Ctrl-C leaves it and does not stop the job):");

    match follow(home, systemctl, job) {
        Ok(Some(state)) => Some(format!("{name}: the job has ended ({state}).")),
        Ok(None) => None,
        Err(e) => Some(format!("{name}: could not follow the log: {e}")),
    }
}

// Attaches to `session` until it is left or ends, and returns what `find` finds then, with a note
// when the session is gone or could not be attached to.
fn visit(
    tmux: &Path,
    session: &Session,
    find: impl Fn() -> Found,
) -> Result<(Found, Option<String>), String> {
    // Asked again, since a new server at the same socket gives its ids anew.
    let left = session.runs(tmux) && attach(tmux, &session.socket, &session.target())?.success();
    let found = find();
    let note = if !found.sessions.iter().any(|now| now.is(session)) {
        Some("the session has ended or does not answer.")
    } else if !left {
        Some("tmux could not attach to the session.")
    } else {
        None
    }
    .map(|note| format!("{}: {note}", short_name(&session.name, MAX_SHOWN)));

    Ok((found, note))
}

// An end of the input reads as an empty line.
fn ask() -> io::Result<String> {
    let mut line = Vec::new();

    print!("Number, or q to quit: ");
    io::stdout().flush()?;
    io::stdin().lock().read_until(b'\n', &mut line)?;

    Ok(String::from_utf8_lossy(&line).trim().into())
}

fn unanswered(silent: &[String]) -> String {
    if silent.is_empty() {
        String::new()
    } else {
        format!("No answer from {}.\n", silent.join(", "))
    }
}

/// What of a name, a title or a path is shown: they come from jails, so nothing else of them
/// reaches a terminal.
pub(crate) fn printable(text: &str) -> String {
    text.bytes()
        .take(MAX_SHOWN)
        .map(|byte| match byte {
            b' '..=b'~' => byte.into(),
            _ => '?',
        })
        .collect()
}

fn cut(text: &str, width: usize) -> String {
    text.chars().take(width).collect()
}

// The worktree tells the sessions of a repository apart, so the repository is shortened first, with
// a mark, so that it cannot pass for another one.
fn short_name(name: &str, room: usize) -> String {
    let room = room.min(MAX_SHOWN);
    let shown = match name.rsplit_once('/') {
        Some((repository, worktree)) => {
            let worktree = printable(worktree);
            let left = room.saturating_sub(worktree.len() + 1);

            if repository.len() <= left {
                format!("{}/{worktree}", printable(repository))
            } else if left == 0 {
                format!("/{worktree}")
            } else {
                format!("{}~/{worktree}", cut(&printable(repository), left - 1))
            }
        }
        None => printable(name),
    };

    cut(&shown, room)
}

fn rows(sessions: &[Session], width: usize) -> String {
    let mut lines = Vec::new();
    let mut above = None;

    for (number, session) in (1..).zip(sessions) {
        let label = session
            .task
            .as_ref()
            .map(|task| format!("task {}", printable(&task.label)));

        if session.is_child() && above != session.task.as_ref() {
            lines.extend(label.as_deref().map(|label| cut(label, width)));
        }

        above = session.task.as_ref();

        let head = format!("{}{number} ", if session.is_child() { "  " } else { "" });
        let tail = format!(
            "  {}  {}",
            session.state,
            if session.attached {
                "attached"
            } else {
                "detached"
            }
        );
        let room = width.saturating_sub(head.len() + tail.len());
        let name = label.filter(|_| !session.is_child()).map_or_else(
            || short_name(&session.name, room),
            |label| cut(&label, room),
        );

        lines.push(format!("{head}{name}{tail}"));

        if !session.title.is_empty() {
            // `printable` lets no title hold the mark, so none can look like a row.
            let indent = " ".repeat(head.len() - MARK.chars().count());
            let title = format!("{MARK}{indent}{}", printable(&session.title));

            lines.push(cut(&title, width));
        }
    }

    lines.iter().map(|line| format!("{line}\n")).collect()
}

// The rows of `jobs`, numbered from `first` on.
fn job_rows(jobs: &[Job], first: usize, width: usize) -> String {
    (first..)
        .zip(jobs)
        .map(|(number, job)| {
            let head = format!("{number} ");
            let tail = format!(
                "  {}  {}{}",
                job.state,
                job.time,
                if job.record.gpu { "  GPU" } else { "" }
            );
            let name = format!("  job {}", printable(&job.record.name));
            let room = width.saturating_sub(head.len() + tail.len());
            let repository = short_name(&job.repository, room.saturating_sub(name.len()));

            format!("{head}{}{tail}\n", cut(&(repository + &name), room))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use host_service::job::{Record, State};

    use super::*;
    use crate::jobs::tests::record;
    use crate::sessions::Task;

    fn job(repository: &str, state: State, gpu: bool) -> Job {
        Job {
            record: Record {
                gpu,
                ..record("/c/app", "train")
            },
            repository: repository.into(),
            state,
            time: "2h".into(),
        }
    }

    #[test]
    fn jobs_are_numbered_after_the_sessions() {
        let found = Found {
            sessions: vec![session(None, Some(1), "app", "Fix it")],
            jobs: vec![
                job("app", State::Running, true),
                job("claude-nix/b", State::Exited(1), false),
                job("a\x1b[2J\u{202e}", State::Unknown, false),
            ],
            silent: vec!["systemctl".into()],
        };

        assert_eq!(
            found.text(0),
            "1 app  idle 3m  attached\n\
             » Fix it\n\
             2 app  job train  running  2h  GPU\n\
             3 claude-nix/b  job train  exited 1  2h\n\
             4 a?[2J???  job train  unknown  2h\n\
             No answer from systemctl.\n"
        );
        assert_eq!(
            job_rows(&found.jobs[1..2], 10, 35),
            "10 clau~/b  job train  exited 1  2h\n"
        );
        assert_eq!(
            job_rows(&found.jobs[..1], 2, 26),
            "2   job   running  2h  GPU\n"
        );
        assert!(matches!(found.entry(1), Some(Entry::Session(_))));
        assert!(
            matches!(found.entry(4), Some(Entry::Job(job)) if job.repository.ends_with('\u{202e}'))
        );
        assert!(found.entry(0).is_none() && found.entry(5).is_none());
    }

    #[test]
    fn a_word_opens_the_only_entry_that_runs_or_the_only_one() {
        let (runs, ended) = (State::Running, State::Exited(0));

        for (sessions, states, opened) in [
            (0, &[][..], None),
            (0, &[runs], Some("job 0")),
            (0, &[ended], Some("job 0")),
            (0, &[ended, runs, State::Unknown], Some("job 1")),
            (0, &[ended, State::Stopping], Some("job 1")),
            (0, &[ended, ended], None),
            (0, &[runs, runs], None),
            (1, &[], Some("session")),
            (1, &[ended, ended], Some("session")),
            (1, &[ended, runs], None),
            (2, &[], None),
            (2, &[ended], None),
        ] {
            let found = Found {
                sessions: (0..sessions)
                    .map(|pid| session(None, Some(pid), "app", ""))
                    .collect(),
                jobs: (0..)
                    .zip(states)
                    .map(|(i, &state)| job(&format!("job {i}"), state, false))
                    .collect(),
                silent: Vec::new(),
            };
            let only = found.only().map(|entry| match entry {
                Entry::Session(_) => "session",
                Entry::Job(job) => &job.repository,
            });

            assert_eq!(only, opened, "{sessions} {states:?}");
        }

        for (states, silent, opens) in [
            (&[][..], "pid 2", true),
            (&[State::Unknown], "pid 2", true),
            (&[State::Unknown], SYSTEMCTL, false),
        ] {
            let mut found = Found {
                sessions: vec![session(None, Some(1), "app", "")],
                jobs: states
                    .iter()
                    .map(|&state| job("app", state, false))
                    .collect(),
                silent: vec![silent.into()],
            };

            assert_eq!(found.only().is_some(), opens, "{states:?} {silent}");
            found.sessions.clear();
            assert_eq!(
                found.only().is_some(),
                opens && !states.is_empty(),
                "{states:?} {silent}"
            );
        }
    }

    fn session(task: Option<&str>, pid: Option<u32>, name: &str, title: &str) -> Session {
        Session {
            task: task.map(|label| Task {
                label: label.into(),
                id: label.into(),
            }),
            pid,
            name: name.into(),
            socket: PathBuf::new(),
            server: "1".into(),
            id: 0,
            state: "idle 3m".into(),
            attached: pid == Some(1),
            title: title.into(),
        }
    }

    #[test]
    fn children_stand_below_their_task() {
        let sessions = [
            session(None, Some(1), "app", "Fix it"),
            session(None, Some(2), "lib", ""),
            session(Some("alpha"), Some(3), "alpha", "Plan"),
            session(Some("alpha"), None, "app", "Build"),
            session(Some("beta"), None, "app+api", "Test"),
            session(Some("beta"), None, "lib", "Lint"),
        ];

        assert_eq!(
            rows(&sessions, usize::MAX),
            "1 app  idle 3m  attached\n\
             » Fix it\n\
             2 lib  idle 3m  detached\n\
             3 task alpha  idle 3m  detached\n\
             » Plan\n\
            \x20 4 app  idle 3m  detached\n\
             »   Build\n\
             task beta\n\
            \x20 5 app+api  idle 3m  detached\n\
             »   Test\n\
            \x20 6 lib  idle 3m  detached\n\
             »   Lint\n"
        );
    }

    #[test]
    fn a_narrow_terminal_cuts_the_name_and_the_title_but_not_the_state() {
        let long = "a-repository-with-a-long-name";
        let sessions = [
            session(None, Some(1), long, "A title with many words in it"),
            session(Some(long), None, long, "A title with many words in it"),
        ];

        assert_eq!(
            rows(&sessions, 30),
            "1 a-reposit  idle 3m  attached\n\
             » A title with many words in i\n\
             task a-repository-with-a-long-\n\
            \x20 2 a-repos  idle 3m  detached\n\
             »   A title with many words in\n"
        );
    }

    #[test]
    fn the_repository_of_a_worktree_is_shortened_first() {
        for (name, room, expected) in [
            ("claude-nix/b", 12, "claude-nix/b"),
            ("claude-nix/b", 11, "claude-n~/b"),
            ("claude-nix/b", 3, "~/b"),
            ("claude-nix/feature", 8, "/feature"),
            ("claude-nix/feature", 4, "/fea"),
            ("claude\n/b\u{7f}", 40, "claude?/b?"),
            ("claude-nix", 6, "claude"),
        ] {
            assert_eq!(short_name(name, room), expected);
        }

        assert_eq!(
            short_name(&format!("{}/b", "x".repeat(60)), usize::MAX),
            format!("{}~/b", "x".repeat(45))
        );
    }

    #[test]
    fn only_printable_ascii_of_a_name_or_title_is_shown() {
        let hostile = "a\x1b[2J\x07\r\nb\t\u{9b}\u{202e}c\u{7f}";
        let sessions = [session(None, Some(1), hostile, hostile)];

        assert_eq!(
            rows(&sessions, usize::MAX),
            "1 a?[2J???b??????c?  idle 3m  attached\n» a?[2J???b??????c?\n"
        );
        assert_eq!(printable(&"x".repeat(200)), "x".repeat(48));
        assert_eq!(printable(&"\u{202e}".repeat(200)), "?".repeat(48));
    }
}
