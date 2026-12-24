//! The removal of finished tasks after the user's confirmation.

use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;
use std::{fs, io, process};

use host_service::task;
use nix::fcntl::{Flock, FlockArg, OFlag};

use crate::config::Config;
use crate::files::{env_dir, run_root};
use crate::list::{finished, marked, root_dirs, task_title};
use crate::question::confirmed;
use crate::tmux::{TMUX_TIMEOUT, task_socket};

/// A finished task that nothing uses; its lock keeps a launcher from starting before it is gone.
struct Unused {
    title: String,
    id: String,
    _lock: Flock<File>,
}

// Prints only validated ids and names, so no byte a session wrote reaches the terminal.
pub(crate) fn clear(config: &Path) -> Result<(), String> {
    let tmux = Config::load(config)?.tmux;
    let root = env_dir("HOME")?.join(task::ROOT);
    let runtime = env_dir("XDG_RUNTIME_DIR")?;
    let selected = unused(&tmux, &root, &runtime)?;

    if selected.is_empty() {
        println!("No finished task to clear.");
        return Ok(());
    }

    println!("Finished tasks:");

    for Unused { title, .. } in &selected {
        println!("  {title}");
    }

    let what = match selected.len() {
        1 => "this task with everything it owns".to_owned(),
        n => format!("these {n} tasks with everything they own"),
    };

    if !confirmed(&format!(
        "Delete {what} (task directory with the final report, state and out directories, \
         name)? Repositories, folder trust and handoffs are kept. [y/N] "
    )) {
        return Err("not confirmed; nothing was deleted".into());
    }

    let mut failed = false;

    for Unused { title, id, .. } in &selected {
        match remove_task(&root, &run_root(&runtime), id) {
            Ok(()) => println!("Deleted {title}"),
            Err(e) => {
                eprintln!("claude-task: {id}: {e}; run claude-meta --clear again");
                failed = true;
            }
        }
    }

    if failed {
        process::exit(1);
    }

    Ok(())
}

fn unused(tmux: &Path, root: &Path, runtime: &Path) -> Result<Vec<Unused>, String> {
    let mut ids: Vec<String> = root_dirs(root)?
        .into_iter()
        .map(|name| match name.strip_suffix(".state") {
            Some(id) if marked(root, id) => id.to_owned(),
            _ => name,
        })
        .filter(|id| task::is_name(id.as_bytes()))
        .collect();

    ids.sort();
    ids.dedup();

    let mut selected = Vec::new();

    for id in ids {
        if !finished(root, &id) {
            continue;
        }

        let sock = task_socket(runtime, &id);
        // Only a tmux that answers with a failure tells that no session, a prompt included, runs.
        let lock = host_service::open_regular(&root.join(format!("{id}.state/lock")))
            .ok()
            .and_then(|file| Flock::lock(file, FlockArg::LockExclusiveNonblock).ok())
            .filter(|_| {
                sock.symlink_metadata()
                    .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                    || host_service::wait(
                        Command::new(tmux)
                            .arg("-N")
                            .arg("-S")
                            .arg(&sock)
                            .arg("list-sessions")
                            .stderr(Stdio::null()),
                        Instant::now() + TMUX_TIMEOUT,
                        0,
                    )
                    .is_some_and(|(status, _)| !status.success())
            });

        match lock {
            None => println!("Kept {}: in use", task_title(root, &id)),
            Some(lock) if finished(root, &id) => {
                selected.push(Unused {
                    title: task_title(root, &id),
                    id,
                    _lock: lock,
                });
            }
            Some(_) => {}
        }
    }

    Ok(selected)
}

// The marker keeps the task finished until `<id>.state` goes last, so a failed or killed
// removal is offered again; an error names a top entry only, never a path inside it.
fn remove_task(root: &Path, task_runtime: &Path, id: &str) -> Result<(), String> {
    let at = |entry: String| move |e: io::Error| format!("{entry}: {e}");
    let state = root.join(format!("{id}.state"));

    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(OFlag::O_NOFOLLOW.bits())
        .open(state.join("clearing"))
        .map_err(at(format!("{id}.state/clearing")))?;
    remove_tree(&task_runtime.join(id)).map_err(at("runtime directory".into()))?;

    if let Err(e) = fs::remove_file(root.join(format!("{id}.sock")))
        && e.kind() != io::ErrorKind::NotFound
    {
        return Err(at(format!("{id}.sock"))(e));
    }

    remove_tree(&root.join(format!("{id}.out"))).map_err(at(format!("{id}.out")))?;

    while let Some(name) = task::name_of(root, id).map_err(at("name".into()))? {
        fs::remove_file(root.join(name)).map_err(at("name".into()))?;
    }

    remove_tree(&root.join(id)).map_err(at(id.into()))?;
    remove_tree(&state).map_err(at(format!("{id}.state")))
}

// A top entry that is no directory is neither followed nor removed.
fn remove_tree(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => Err(io::Error::other("not a directory")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}
