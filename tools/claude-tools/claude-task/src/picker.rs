//! The numbered list of running sessions, from which the user picks one to attach to.

use std::io::{self, BufRead, IsTerminal, Write};
use std::os::fd::AsFd;
use std::path::Path;

use host_prompt::MARK;
use host_service::{json_string, task};

use crate::files::env_dir;
use crate::sessions::{Session, matching, running};
use crate::tmux::{attach, attach_only};

const MAX_SHOWN: usize = 48;

type Found = (Vec<Session>, Vec<String>);

/// Attaches to the one session `word` names, or lists the sessions it names, all without it, and
/// attaches to those the user picks until they quit. Without a terminal on stdin it only lists.
pub(crate) fn pick(tmux: &Path, word: Option<&str>) -> Result<(), String> {
    let root = env_dir("HOME")?.join(task::ROOT);
    let runtime = env_dir("XDG_RUNTIME_DIR")?;
    let find = || {
        let (sessions, silent) = running(tmux, &runtime, &root);
        let sessions = match word {
            Some(word) => matching(sessions, word, task::resolve(&root, word).ok().as_deref()),
            None => sessions,
        };

        (sessions, silent)
    };
    let interactive = io::stdin().is_terminal();
    let (mut sessions, mut silent) = find();
    let mut note = None;

    if let Some(word) = word {
        match &sessions[..] {
            [] => {
                print!("{}", unanswered(&silent));
                return Err(format!("no running session matches {}", json_string(word)));
            }
            [session] if interactive => {
                return attach_only(tmux, &session.socket, &session.target());
            }
            _ => {}
        }
    }

    loop {
        let (width, _) = host_prompt::window_size(io::stdout().as_fd());

        print!("{}", rows(&sessions, width.into()));
        print!("{}", unanswered(&silent));

        if let Some(note) = note.take() {
            println!("{note}");
        }
        if sessions.is_empty() && silent.is_empty() {
            println!("No {}session is running.", word.map_or("", |_| "matching "));
        }
        if sessions.is_empty() || !interactive {
            return Ok(());
        }

        let choice = ask().map_err(|e| format!("terminal: {e}"))?;

        if matches!(choice.as_str(), "" | "q") {
            return Ok(());
        }

        let Some(session) = choice
            .parse::<usize>()
            .ok()
            .and_then(|number| sessions.get(number.checked_sub(1)?))
        else {
            note = Some("That is no number in the list.".into());
            (sessions, silent) = find();
            continue;
        };

        ((sessions, silent), note) = visit(tmux, session, find)?;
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
    let note = if !found.0.iter().any(|now| now.is(session)) {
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

// Titles and paths come from jails, so nothing of them reaches the terminal but this.
fn printable(text: &str) -> String {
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

// A width of 0 is no terminal's.
fn rows(sessions: &[Session], width: usize) -> String {
    let width = if width == 0 { usize::MAX } else { width };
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::sessions::Task;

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
            rows(&sessions, 0),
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
            rows(&sessions, 0),
            "1 a?[2J???b??????c?  idle 3m  attached\n» a?[2J???b??????c?\n"
        );
        assert_eq!(printable(&"x".repeat(200)), "x".repeat(48));
        assert_eq!(printable(&"\u{202e}".repeat(200)), "?".repeat(48));
    }
}
