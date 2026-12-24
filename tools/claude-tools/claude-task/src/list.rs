//! The list of tasks the start prints, with their sessions or their state and progress.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use std::{fs, io};

use host_service::task;

use crate::config::Config;
use crate::files::{env_dir, held};
use crate::local_time::local;
use crate::status::progress;
use crate::tmux::{MAX_TMUX_OUTPUT, TMUX_TIMEOUT, task_socket};

const MAX_LISTED: usize = 64;

// Prints only validated ids, names, slugs and session names, and counts and times the host
// computes, so no other byte from the task root, a `status.md` or tmux reaches the terminal.
pub(crate) fn list(config: &Path) -> Result<(), String> {
    let tmux = Config::load(config)?.tmux;
    let root = env_dir("HOME")?.join(task::ROOT);
    let runtime = env_dir("XDG_RUNTIME_DIR")?;
    let mut ids: Vec<String> = root_dirs(&root)?
        .into_iter()
        .filter(|id| task::is_name(id.as_bytes()))
        .collect();

    ids.sort();

    for id in ids {
        let meta = held(&root.join(format!("{id}.state/lock")));
        let sock = task_socket(&runtime, &id);
        let sessions = sock
            .symlink_metadata()
            .ok()
            .and_then(|_| {
                host_service::wait(
                    Command::new(&tmux)
                        .arg("-N")
                        .arg("-S")
                        .arg(&sock)
                        .args(["list-sessions", "-F", "#{session_name}"])
                        .stderr(Stdio::null()),
                    Instant::now() + TMUX_TIMEOUT,
                    MAX_TMUX_OUTPUT,
                )
            })
            .filter(|(status, _)| status.success())
            .map(|(_, out)| String::from_utf8_lossy(&out).into_owned())
            .unwrap_or_default();
        // A prompt session on the task server has a name tmux numbered and no launch record.
        let children: Vec<&str> = sessions
            .lines()
            .filter(|name| {
                task::is_session(name.as_bytes())
                    && fs::symlink_metadata(sock.with_file_name(format!("{name}.json")))
                        .is_ok_and(|record| record.is_file())
            })
            .collect();

        let name = task_name(&root, &id);

        if !meta && children.is_empty() {
            println!(
                "{id} {} {}",
                name.as_deref().unwrap_or("-"),
                state_and_progress(&root, &id)
            );
            continue;
        }

        let fields = [
            id.as_str(),
            name.as_deref().unwrap_or("-"),
            if meta { "meta" } else { "-" },
        ];

        println!("{}", [&fields[..], &children].concat().join(" "));
    }

    Ok(())
}

fn state_and_progress(root: &Path, id: &str) -> String {
    let out = root.join(format!("{id}.out"));
    let sessions = out_sessions(&out);
    let progress: Vec<_> = sessions
        .iter()
        .map(|session| progress(&out.join(session).join("status.md")))
        .collect();
    let time = progress
        .iter()
        .flatten()
        .map(|(_, age)| *age)
        .min()
        .and_then(|age| {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();

            // A session can set an mtime before 1970, which gives an age larger than now.
            local(now.saturating_sub(age)).ok()
        })
        .map_or("-".into(), |tm| {
            format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}",
                tm.tm_year + 1900,
                tm.tm_mon + 1,
                tm.tm_mday,
                tm.tm_hour,
                tm.tm_min
            )
        });
    let counts: String = sessions
        .iter()
        .zip(&progress)
        .take(MAX_LISTED)
        .map(|(session, progress)| match progress {
            Some((packages, _)) => format!(
                " {session}={}/{}",
                packages.iter().filter(|(_, s)| *s == "done").count(),
                packages.len()
            ),
            None => format!(" {session}=-"),
        })
        .collect();
    let word = if finished(root, id) {
        "done"
    } else {
        "inactive"
    };

    format!("{word}{counts} {time}")
}

fn out_sessions(out: &Path) -> Vec<String> {
    if !fs::symlink_metadata(out).is_ok_and(|meta| meta.is_dir()) {
        return Vec::new();
    }

    let mut sessions: Vec<String> = fs::read_dir(out)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|session| task::is_session(session.as_bytes()))
        .collect();

    sessions.sort();
    sessions
}

pub(crate) fn root_dirs(root: &Path) -> Result<Vec<String>, String> {
    Ok(match fs::read_dir(root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.map_err(|e| format!("{}: {e}", root.display()))?,
    }
    .filter_map(Result::ok)
    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
    .filter_map(|entry| entry.file_name().into_string().ok())
    .collect())
}

fn task_name(root: &Path, id: &str) -> Option<String> {
    task::is_generated(id.as_bytes())
        .then(|| task::name_of(root, id).ok().flatten())
        .flatten()
}

pub(crate) fn task_title(root: &Path, id: &str) -> String {
    match task_name(root, id) {
        Some(name) => format!("{name} ({id})"),
        None => id.to_owned(),
    }
}

fn regular(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
}

pub(crate) fn marked(root: &Path, id: &str) -> bool {
    regular(&root.join(format!("{id}.state/clearing")))
}

pub(crate) fn finished(root: &Path, id: &str) -> bool {
    if marked(root, id) {
        return true;
    }

    let out = root.join(format!("{id}.out"));
    let launched: Vec<PathBuf> = out_sessions(&out)
        .into_iter()
        .map(|session| out.join(session).join("status.md"))
        .filter(|status| {
            !fs::symlink_metadata(status).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        })
        .collect();

    !launched.is_empty()
        && launched.iter().all(|status| {
            progress(status).is_some_and(|(packages, _)| {
                !packages.is_empty() && packages.iter().all(|(_, state)| *state == "done")
            })
        })
        && regular(&root.join(format!("{id}/report.md")))
}
