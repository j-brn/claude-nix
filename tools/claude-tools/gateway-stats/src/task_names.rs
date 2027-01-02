//! The names given to the meta tasks, which outlive the directories of the tasks.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use anyhow::Result;
use usage_format::{MAX_TASK_NAMES, TaskName, TaskNames};

use crate::files::{self, if_exists};
use crate::usage_dir::UsageDir;

/// The names kept so far.
///
/// # Errors
///
/// When their file exists but cannot be read.
pub fn read(usage: &UsageDir) -> Result<TaskNames> {
    let json = if_exists(fs::read(usage.task_names()))?;

    Ok(json
        .map(|json| TaskNames::parse(&json))
        .transpose()?
        .unwrap_or_default())
}

/// Adds the names that the symlinks `<name> -> <id>` in `tasks` give to those kept so far. Beyond
/// the most names, those without a link go first. Kept names that cannot be read are replaced.
///
/// # Errors
///
/// When `tasks` exists but cannot be listed, or the names cannot be written.
pub fn update(usage: &UsageDir, tasks: &Path) -> Result<()> {
    let kept = read(usage)
        .inspect_err(|e| eprintln!("claude-gateway-stats: task-names.json: {e:#}"))
        .ok();
    let mut names: BTreeMap<TaskName, TaskName> = linked(tasks)?
        .into_iter()
        .rev()
        .take(MAX_TASK_NAMES)
        .collect();

    for (id, name) in kept.iter().flat_map(TaskNames::names).rev() {
        if names.len() == MAX_TASK_NAMES {
            break;
        }

        names.entry(id.clone()).or_insert_with(|| name.clone());
    }

    let names = TaskNames::new(names)?;

    if kept.as_ref() != Some(&names) {
        files::replace(&usage.task_names(), &serde_json::to_vec(&names)?, None)?;
    }

    Ok(())
}

/// The name of each task id that a symlink in `tasks` names. No link is followed.
fn linked(tasks: &Path) -> io::Result<BTreeMap<TaskName, TaskName>> {
    let mut names = BTreeMap::new();

    for entry in if_exists(fs::read_dir(tasks))?.into_iter().flatten() {
        let entry = entry?;
        let Ok(id) = fs::read_link(entry.path()) else {
            continue;
        };
        let name = |path: &Path| TaskName::new(path.to_str()?).ok();

        if let (Some(id), Some(name)) = (name(&id), name(Path::new(&entry.file_name()))) {
            names.insert(id, name);
        }
    }

    Ok(names)
}
