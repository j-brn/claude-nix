//! The numbered list of running sessions, from which the user picks one to attach to.

use std::io::{self, BufRead, IsTerminal, Write};
use std::mem;
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use host_prompt::MARK;
use host_service::{json_string, task};
use nix::sys::termios::{FlushArg, tcflush};

use crate::files::env_dir;
use crate::sessions::{Session, matching, running};
use crate::tmux::attach_command;

const MAX_SHOWN: usize = 48;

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
    let failed = |e: io::Error| format!("{}: {e}", tmux.display());
    let terminal = |e: io::Error| format!("terminal: {e}");
    let interactive = io::stdin().is_terminal();
    let (mut sessions, mut silent) = find();
    let mut note = None;
    let mut attached = false;

    if let Some(word) = word {
        match &sessions[..] {
            [] => {
                print!("{}", unanswered(&silent));
                return Err(format!("no running session matches {}", json_string(word)));
            }
            [session] if interactive => return Err(failed(attach(tmux, session).exec())),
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
        // Keys typed for a session that has just ended are no choice, nor a command for the shell.
        if mem::take(&mut attached) {
            tcflush(io::stdin(), FlushArg::TCIFLUSH).map_err(|e| terminal(e.into()))?;
        }
        if sessions.is_empty() && silent.is_empty() {
            println!("No {}session is running.", word.map_or("", |_| "matching "));
        }
        if sessions.is_empty() || !interactive {
            return Ok(());
        }

        let choice = ask().map_err(terminal)?;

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

        // Asked again, since a new server at the same socket gives its ids anew.
        attached = session.runs(tmux);

        let left = attached && attach(tmux, session).status().map_err(failed)?.success();
        let (now, now_silent) = find();

        note = if !now.iter().any(|now| now.is(session)) {
            Some("the session has ended or does not answer.")
        } else if !left {
            Some("tmux could not attach to the session.")
        } else {
            None
        }
        .map(|note| format!("{}: {note}", printable(&session.name)));
        (sessions, silent) = (now, now_silent);
    }
}

fn attach(tmux: &Path, session: &Session) -> Command {
    attach_command(tmux, &session.socket, &format!("${}", session.id))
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

// A width of 0 is no terminal's.
fn rows(sessions: &[Session], width: usize) -> String {
    let width = if width == 0 { usize::MAX } else { width };
    let cut = |text: &str, width: usize| text.chars().take(width).collect::<String>();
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
        let name = label
            .filter(|_| !session.is_child())
            .unwrap_or_else(|| printable(&session.name));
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

        lines.push(format!("{head}{}{tail}", cut(&name, room)));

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
