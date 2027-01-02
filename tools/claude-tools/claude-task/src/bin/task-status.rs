//! The launcher's status client inside the meta orchestrator's jail: prints one row
//! per child session with its tmux session, current package and state, packages done
//! of the total, seconds since its `status.md` changed, `prompt` while it waits on a host
//! prompt, `view` while the user looks at an agent's transcript or the agents screen there,
//! `dialog?` when it may sit at a dialog of its own and `busy <n>m` when its screen
//! stands still while its running work was last listed n minutes ago. Exits 0 on a status
//! reply, 1 on any other reply or an output error, and 125 when no reply came.
//!
//! With `--title` it is the meta session's `UserPromptSubmit` hook instead: it prints the
//! hook output that titles the session `<name> (<id>)` once the task has a name, and
//! otherwise prints nothing and exits 0, so it never blocks a prompt.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;
use std::{env, io, process};

use clap::Parser;
use host_service::{NOT_RUN, task};
use nix::sys::signal::{SigHandler, Signal, signal};
use serde::Deserialize;
use serde_json::json;

#[derive(Parser)]
struct Cli {
    /// Run as the meta session's `UserPromptSubmit` hook and title the session after the
    /// task's name.
    #[arg(long)]
    title: bool,
}

#[derive(Deserialize)]
struct Reply {
    status: Vec<Row>,
}

#[derive(Deserialize)]
struct Hook {
    session_title: Option<String>,
}

#[derive(Deserialize)]
struct Named {
    name: Option<String>,
}

#[derive(Deserialize)]
struct Row {
    slug: String,
    session: String,
    prompt: bool,
    dialog: bool,
    busy: Option<u64>,
    #[serde(default)]
    view: bool,
    package: Option<String>,
    state: Option<String>,
    done: Option<u64>,
    total: Option<u64>,
    age: Option<u64>,
}

fn fail(reason: &str) -> i32 {
    let _ = io::stderr().write_all(format!("task-status: {reason}\n").as_bytes());

    NOT_RUN
}

fn table(rows: &[Row]) -> String {
    let dash = || "-".to_owned();
    let cells: Vec<[String; 7]> = rows
        .iter()
        .map(|row| {
            [
                row.slug.clone(),
                row.session.clone(),
                row.package.clone().unwrap_or_else(dash),
                row.state.clone().unwrap_or_else(dash),
                row.done
                    .zip(row.total)
                    .map_or_else(dash, |(done, total)| format!("{done}/{total}")),
                row.age.map_or_else(dash, |age| format!("{age}s")),
                if row.prompt {
                    "prompt".into()
                } else if row.view {
                    "view".into()
                } else if row.dialog {
                    "dialog?".into()
                } else {
                    row.busy
                        .map_or_else(String::new, |age| format!("busy {}m", age / 60))
                },
            ]
        })
        .collect();
    let widths: Vec<usize> = (0..7)
        .map(|i| cells.iter().map(|row| row[i].len()).max().unwrap_or(0))
        .collect();

    cells
        .iter()
        .map(|row| {
            let line: Vec<String> = row
                .iter()
                .zip(&widths)
                .map(|(cell, &width)| format!("{cell:width$}"))
                .collect();

            format!("{}\n", line.join("  ").trim_end())
        })
        .collect()
}

fn run() -> i32 {
    let path = env::var_os(task::ENV_SOCK).unwrap_or_default();

    if path.is_empty() {
        return fail("no launcher for this session (CLAUDE_TASK_SOCK is empty)");
    }

    let sent = UnixStream::connect(&path).and_then(|mut conn| {
        conn.write_all(b"{\"status\":{}}\n")?;
        Ok(conn)
    });
    let conn = match sent {
        Ok(conn) => conn,
        Err(e) => return fail(&format!("launcher unreachable: {e}")),
    };
    let mut line = String::new();

    if BufReader::new(conn).read_line(&mut line).is_err() || !line.ends_with('\n') {
        return fail("launcher closed the connection");
    }

    let Ok(reply) = serde_json::from_str::<Reply>(&line) else {
        let _ = io::stderr().write_all(format!("task-status: {line}").as_bytes());
        return 1;
    };
    let mut out = io::stdout().lock();

    if let Err(e) = out
        .write_all(table(&reply.status).as_bytes())
        .and_then(|()| out.flush())
    {
        fail(&e.to_string());
        return 1;
    }

    0
}

fn title_output(reply: &str, id: &str) -> Option<String> {
    let name = serde_json::from_str::<Named>(reply).ok()?.name?;

    (task::is_given_name(name.as_bytes()) && task::is_name(id.as_bytes())).then(|| {
        let output = json!({ "hookSpecificOutput": {
            "hookEventName": "UserPromptSubmit",
            "sessionTitle": format!("{name} ({id})"),
        } });

        format!("{output}\n")
    })
}

// Every branch exits 0 without plain text: exit 2 would block the prompt, and plain text
// would go into Claude's context.
fn title() {
    let dir = env::var_os(task::ENV_DIR).unwrap_or_default();
    let id = Path::new(&dir)
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default();
    let mut input = Vec::new();

    if io::stdin().read_to_end(&mut input).is_err() {
        return;
    }

    // A title set with /rename or from a handoff stays, and needs no launcher.
    match serde_json::from_slice::<Hook>(&input) {
        Ok(Hook {
            session_title: Some(title),
        }) if title != id => return,
        Err(_) => return,
        Ok(_) => {}
    }

    let path = env::var_os(task::ENV_SOCK).unwrap_or_default();
    let timeout = Some(Duration::from_secs(3));
    let Ok(mut conn) = UnixStream::connect(&path) else {
        return;
    };
    let mut line = String::new();

    if conn.set_read_timeout(timeout).is_err()
        || conn.set_write_timeout(timeout).is_err()
        || conn.write_all(b"{\"status\":{}}\n").is_err()
        || BufReader::new(conn).read_line(&mut line).is_err()
        || !line.ends_with('\n')
    {
        return;
    }

    if let Some(output) = title_output(&line, id) {
        // A closed stdout must not become a non-zero exit: the hook always exits 0.
        let _ = io::stdout().write_all(output.as_bytes());
    }
}

fn main() {
    if Cli::parse().title {
        title();
        process::exit(0);
    }

    // Restores SIGPIPE so `task-status | head` ends quietly.
    // SAFETY: no other thread exists yet, and SIG_DFL is a valid disposition.
    let _ = unsafe { signal(Signal::SIGPIPE, SigHandler::SigDfl) };

    process::exit(run());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_needs_a_given_name_in_the_reply_and_a_task_id() {
        let reply = |name: &str| format!("{{\"status\":[],\"name\":{name}}}\n");

        assert_eq!(
            title_output(&reply("\"alpha\""), "task-1211-1030").as_deref(),
            Some(
                "{\"hookSpecificOutput\":{\"hookEventName\":\"UserPromptSubmit\",\
                 \"sessionTitle\":\"alpha (task-1211-1030)\"}}\n"
            )
        );
        for (reply, id) in [
            (reply("null"), "task-1211-1030"),
            (reply("\"task-alpha\""), "task-1211-1030"),
            (reply("\"Alpha\""), "task-1211-1030"),
            (reply("\"a b\""), "task-1211-1030"),
            (reply("1"), "task-1211-1030"),
            ("not json\n".into(), "task-1211-1030"),
            (reply("\"a\\nb\""), "task-1211-1030"),
            (reply("\"alpha\""), ""),
            (reply("\"alpha\""), "Task 1"),
            ("{\"started\":[],\"refused\":[]}\n".into(), "task-1211-1030"),
            ("{\"status\":[],\"name\":".into(), "task-1211-1030"),
        ] {
            assert_eq!(title_output(&reply, id), None, "{reply} {id}");
        }
    }
}
