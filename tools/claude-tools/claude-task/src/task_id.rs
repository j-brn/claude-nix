//! The id a task starts under: the argument the user gave, or a generated one that is free.

use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io, iter};

use host_service::{json_string, task};

use crate::local_time::local;
use crate::request::check_task;

pub(crate) fn check_argument(task: &str) -> Result<(), String> {
    // A repository given without the task name before it would be read as the task.
    if task.contains('/') || task == "." || task == ".." {
        return Err(format!(
            "{} is a path, not a task name; name the task first, as in claude-meta <task> \
             <repo>..., or run claude-meta alone for a discovery task",
            json_string(task)
        ));
    }

    check_task(task)
}

/// A free id generated from the current time, for a task started without a name.
pub(crate) fn new_id(root: &Path) -> Result<String, String> {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "the clock is set before 1970")?
        .as_secs();

    free_id(root, &generated_id(secs)?)
}

fn generated_id(secs: u64) -> Result<String, String> {
    let tm = local(secs)?;

    Ok(format!(
        "task-{:02}{:02}-{:02}{:02}",
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min
    ))
}

fn ids(base: &str) -> impl Iterator<Item = String> {
    iter::once(base.to_owned()).chain((2..=9).map(move |n| format!("{base}-{n}")))
}

fn all_taken(base: &str) -> String {
    format!(
        "{base} and {base}-2 to {base}-9 are taken; start again in a minute or name the task, \
         as in claude-meta <task>"
    )
}

// Leftovers of a removed task and a name still linked to the id would pass to a new task.
fn free_id(root: &Path, base: &str) -> Result<String, String> {
    let missing = |path: PathBuf| {
        fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    };

    for id in ids(base) {
        if !["", ".state", ".out"]
            .iter()
            .all(|suffix| missing(root.join(format!("{id}{suffix}"))))
        {
            continue;
        }

        match task::name_of(root, &id) {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(id),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(id),
            Err(e) => return Err(format!("{}: {e}", root.display())),
        }
    }

    Err(all_taken(base))
}

// mkdir fails on any existing entry, a symlink included, so two starts never share an id.
pub(crate) fn create_id(root: &Path, id: &str) -> Result<(), String> {
    let path = root.join(id);

    DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => {
                format!("{id} was taken while the prompt was open; run claude-meta again")
            }
            _ => format!("{}: {e}", path.display()),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, symlink};
    use std::{env, process};

    #[test]
    fn a_generated_id_names_the_local_minute() {
        // A multiple of 60; current time zones' whole-minute offsets keep it a minute's start.
        let start = 1_765_449_000;
        let id = generated_id(start).unwrap();

        assert!(task::is_generated(id.as_bytes()), "{id}");
        assert_eq!(id.len(), "task-MMDD-HHMM".len());
        assert_eq!(generated_id(start + 59).unwrap(), id);
        assert_ne!(generated_id(start + 60).unwrap(), id);
        assert_eq!(
            generated_id(u64::MAX),
            Err("the clock is out of range".into())
        );
    }

    fn root(name: &str) -> PathBuf {
        let root = env::temp_dir().join(format!("claude-task-{name}-{}", process::id()));

        let _ = fs::remove_dir_all(&root);
        fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    fn an_id_with_leftovers_or_a_name_is_taken_up_to_9() {
        let root = root("free-id");
        let base = "task-1211-1030";
        let mut free = vec![free_id(&root.join("missing"), base)];
        let mut taken = |path: &str, kind: &str| {
            let path = root.join(path.replace("@", base));

            match kind {
                "dir" => fs::create_dir(path).unwrap(),
                "file" => fs::write(path, "").unwrap(),
                target => symlink(target.replace("@", base), path).unwrap(),
            }
            free.push(free_id(&root, base));
        };

        taken("@", "dir");
        taken("@-2.state", "file");
        taken("@-3.out", "dir");
        taken("ghost", "@-4");
        taken("@-5", "elsewhere");
        for n in 6..=8 {
            taken(&format!("@-{n}"), "dir");
        }
        taken("@-9.out", "@");

        fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            free,
            [
                Ok(base.into()),
                Ok(format!("{base}-2")),
                Ok(format!("{base}-3")),
                Ok(format!("{base}-4")),
                Ok(format!("{base}-5")),
                Ok(format!("{base}-6")),
                Ok(format!("{base}-7")),
                Ok(format!("{base}-8")),
                Ok(format!("{base}-9")),
                Err(all_taken(base)),
            ]
        );
        assert_eq!(
            all_taken(base),
            "task-1211-1030 and task-1211-1030-2 to task-1211-1030-9 are taken; start again \
             in a minute or name the task, as in claude-meta <task>"
        );
    }

    #[test]
    fn an_id_taken_while_the_prompt_was_open_is_refused() {
        let root = root("create-id");
        let (id, link) = ("task-1211-1030", "task-1211-1031");
        let refused = |id: &str| {
            Err(format!(
                "{id} was taken while the prompt was open; run claude-meta again"
            ))
        };

        symlink("elsewhere", root.join(link)).unwrap();

        let results = [
            create_id(&root, id),
            create_id(&root, id),
            create_id(&root, link),
        ];
        let mode = fs::symlink_metadata(root.join(id)).unwrap().mode() & 0o7777;

        fs::remove_dir_all(&root).unwrap();
        assert_eq!(results, [Ok(()), refused(id), refused(link)]);
        assert_eq!(mode, 0o700);
    }
}
