//! What the tests read from and expect in a task's files.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

use host_service::task;
use serde_json::{Value, json};

use crate::fixture::{CLAUDE_LAUNCHER, Launcher, TASK};

pub(crate) const DONE: &str = "a | done | -\n";

pub(crate) fn changed() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_449_030)
}

pub(crate) fn mode(path: impl AsRef<Path>) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

pub(crate) fn root_entries(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();

    names.sort();
    names
}

pub(crate) fn generated_ids(root: &Path) -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| task::is_generated(name.as_bytes()) && root.join(name).is_dir())
        .collect();

    ids.sort();
    ids
}

pub(crate) fn task_vars(env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    env.iter()
        .filter(|(name, _)| {
            ["CLAUDE_TASK_", "CLAUDE_BIND_", "CLAUDE_HANDOFF_"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// The launch record of a session of `app` in the task `demo`, which also holds `lib`.
pub(crate) fn launch_record(l: &Launcher, line: Option<&str>, out: &str, brief: &str) -> Value {
    let (app, lib) = (l.repo("app"), l.repo("lib.rs"));
    let root = l.fx.root.display();
    let mut record = json!({
        "task": TASK,
        "slug": "app",
        "repository": app,
        "brief": brief,
        "claude": CLAUDE_LAUNCHER,
        "environment": {
            "CLAUDE_SSH_AGENT": "",
            "CLAUDE_SSH_FETCH": "",
            "CLAUDE_REVIEW": "",
            "CLAUDE_GPU": "",
            "CLAUDE_GATEWAY": "",
            "CLAUDE_PRESET": "anthropic",
            "CLAUDE_HOST_EXEC": "off",
            "CLAUDE_TASK_ROLE": "child",
            "CLAUDE_TASK_DIR": format!("{root}/demo"),
            "CLAUDE_TASK_OUT": out,
            "CLAUDE_TASK_ADD_DIRS": format!("{root}/demo:{out}"),
            "CLAUDE_HANDOFF_DIR": format!("{out}/handoffs"),
            "CLAUDE_HANDOFF_FILE": brief,
            "CLAUDE_BIND_RO": format!("{lib}:{root}/demo"),
            "CLAUDE_BIND_RW": out,
        },
    });

    if let Some(line) = line {
        record["line"] = json!(line);
    }

    record
}
